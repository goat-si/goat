# Lane goat2_ssh_fleet_connect

Owner request (2026-12-05): GOAT 2 connects a machine over SSH for every kind of host, with an add/connect flow as
easy as GOAT 1's, reachable from the UI, MCP (agents) and the `goat2` CLI, and the Fleet page connects machines and
shows each machine's versions (GOAT 2 server, provider runtimes, behind the latest Nightly or not).

Method: `cxc-loop`, one GOAT 1 comparison per cycle. GOAT 1 = `~/Developer/goat` @ `916b5ccc1b2` (origin/dev).
GOAT 2 = `origin/goat2` @ `6ac31fa8ab` (cycle 0). Full GOAT 1 inventory with copy strings:
`~/.cache/goat2/scratch/ssh_fleet_connect/goat1-ssh-fleet-inventory.md` (research task thr_977e177e33db29f548bb88d99468037c).

"Ovis-level": in GOAT 1 the word appears only in `NOTICE:14-15` (Ovis, the Herdr browser/phone client with SSH remote
PCs, credited for relay notes). The bar is therefore GOAT 1's one-step add: pick an alias or type an address, review
the host key once, and GOAT installs and connects the machine.

## Security floor (from GOAT 1, kept in GOAT 2)

- First connect probes with the user's own known_hosts, `StrictHostKeyChecking=yes`, `PreferredAuthentications=none`
  and the read-only option floor (BatchMode, no forwarding, no ControlMaster, no RemoteCommand)
  (v1 `packages/ssh/src/preflight.ts:214-226`, `packages/ssh/src/probeOptions.ts:8-24`).
- An unknown key is collected into a disposable known_hosts (accept-new, no auth) and only the person sees
  `SHA256:… (<algorithm>)` (v1 `packages/ssh/src/hostKey.ts:74-134`, `apps/server/src/sshRemote/SshDeviceAdd.ts:125-129`).
- Approval re-collects the key and pins only the same key: `~/.ssh/goat2-hosts/<alias>.known_hosts` +
  `<alias>.conf` (HostKeyAlias, UserKnownHostsFile, GlobalKnownHostsFile /dev/null, StrictHostKeyChecking yes,
  UpdateHostKeys no, HostKeyAlgorithms) behind one `Include ~/.ssh/goat2-hosts/*.conf`, verified with `ssh -G`
  (v1 `apps/server/src/cloudMachines/sshConfig.ts:39-111, 315-391`). GOAT 2 uses `goat2-hosts` so it never touches
  GOAT 1's `goat-hosts`.
- A changed key is refused; GOAT never re-pins. Recovery is Forget, then add again (v1 `SshHostSetup.ts:598-636`).
- Agents never see fingerprints and cannot approve a key; private keys and passwords are never stored or printed;
  `ssh -G` output is parsed, never echoed; no credential in any URL.

## Parity table

Verdicts are for GOAT 2 against GOAT 1. "v1" anchors are `916b5ccc1b2`; GOAT 2 anchors are the cycle's origin/goat2.

### 1. SSH target kinds

| # | Capability | GOAT 1 | GOAT 2 today | Verdict |
|---|---|---|---|---|
| 1.1 | List `~/.ssh/config` aliases (literal Host names, recursive globbed Include, known_hosts entries) | `packages/ssh/src/config.ts:73-155, 364-443` | `ssh_hosts_list` (`crates/goat2-host-service/src/ssh/config_hosts.rs` list_ssh_hosts: readconf split, globbed Include with cycle cut, known_hosts with non-default ports as `host:port`) | present |
| 1.2 | Alias with ProxyJump / ProxyCommand / IdentityFile / IdentitiesOnly / Port / User | `SshHostSetup.ts:367-394`, `sshConfig.ts:51-59` | Resolved with `ssh -G`; jump routes flattened with strict checking on every hop (`host_key.rs` jump_options, ports `probeOptions.ts:26-101`); GOAT aliases keep HostName/Port/User/ProxyJump/ProxyCommand/IdentityFile (`pin.rs` conf_text) | present |
| 1.3 | Typed `user@host[:port]` / `[v6]:port` with separate user/port | `packages/shared/src/sshDestination.ts:1-81` | `crates/goat2-host-service/src/ssh/destination.rs` (same rules and copy; IPv6 passed bare with `-p`) | present |
| 1.4 | Key and ssh-agent auth | `packages/ssh/src/tunnel.ts:2309-2400` | Key/agent only, BatchMode (`host_prepare.rs:176-190`) | present |
| 1.5 | Password / keyboard-interactive auth | desktop only, SSH_ASKPASS prompt (`DesktopSshPasswordPrompts.ts:226-484`) | Out of scope: the owner asked for key or agent auth; GOAT says "GOAT signs in with your SSH keys or ssh-agent only" and offers `ssh-copy-id` | n/a |
| 1.6 | Linux and macOS targets | `packages/ssh/src/preflight.ts:22-48` | `host_prepare.rs:1250-1310` | present |
| 1.7 | Windows OpenSSH targets | `packages/ssh/src/runtimeWindows.ts:42-127`, `sshRuntimeGitBash.ts:7-90` | PowerShell probe after a failed POSIX probe (cmd.exe, PowerShell or Git Bash DefaultShell), `install-goat2-server.ps1` uploaded and run through `-EncodedCommand`, PowerShell health, provider diagnosis, Pen join and identity (`crates/goat2-host-service/src/ssh/host_prepare_windows.rs`); not run against a real Windows host | present |
| 1.8 | Pen-provided aliases (`goat2-pen-<name>`, pinned by Pen) | `apps/pen/internal/cli/sshconfig.go:16-171` | Listed through Pen's Include (source `pen`); connect attaches without a new invite and finds the member by its Pen node id (`connect.rs`) | present |
| 1.9 | Host-key floor: unknown key reviewed and pinned, changed key refused | inventory (b), `hostKey.ts:74-134`, `managedTrust.ts:17-155` | Unknown key collected without sign-in and shown only to the person; single-use token bound to request, endpoint and key; pin under `~/.ssh/goat2-hosts` checked and passed on every use; changed key refused, never re-pinned; `StrictHostKeyChecking=yes`, no shared connections (`host_key.rs`, `pin.rs`, `connect.rs`, `host_prepare.rs`) | present |

### 2. Add / connect UX

| # | Capability | GOAT 1 | GOAT 2 today | Verdict |
|---|---|---|---|---|
| 2.1 | "Add device" entry from Settings | `ConnectionEnvironmentsSection.tsx:1704-1732` | Settings › Machines "Add a machine" opens the dialog when the host advertises `sshConnect` (`apps/web/src/settings/MachinesSettingsPage.tsx`, `apps/web/src/fleet/useAddMachine.tsx`) | present |
| 2.2 | Host field with alias autocomplete, Username, Port | `ConnectionEnvironmentsSection.tsx:1496-1620` | `apps/web/src/fleet/AddMachineDialog.tsx`: "SSH host or alias" with the host list, Username, Port | present |
| 2.3 | Preflight checklist (Reachability, Host key, SSH key sign-in, OS, Disk, GOAT runtime) with fixes | `SshPreflightChecklist.tsx:22-124`, `preflight.ts:92-495` | One result per connect: the step reached, one sentence and a fix command (`SshConnectResult.step/message/fix`); no row-by-row checklist, no disk check | partial |
| 2.4 | "Trust this SSH host?" review with fingerprint, Approve / Decline | `ConnectionEnvironmentsSection.tsx:981-999, 1643-1654`, `HandoffReview.tsx:19-92` | AddMachineDialog review: "<host> presented this key…", `SHA256:… (algorithm)`, "Only you see these details. Agents never do.", Approve / Decline | present |
| 2.5 | Install the matching GOAT on the remote, verified | `runtimeProvisioning.ts:53-118` | `ssh_connect` runs host_prepare with this build's release feed (SHA-256 verified by the installer), pinned options on every ssh/scp | present |
| 2.6 | Join the machine to this GOAT (connected, reconnects) | `SshDeviceAdd.ts` connected outcome | Pen invite from this machine's Pen, install with `--join`, wait for the member whose Pen node id the host reports | present |
| 2.7 | Key-auth help (copy `ssh-copy-id` command) | `packages/contracts/src/sshHost.ts:408-434` | `failure auth_failed` with `fix: ssh-copy-id <alias>` shown in the dialog and CLI | present |
| 2.8 | Forget host (remove pin, stop server if idle) | `SshHostSetup.ts:1173-1219` | Dialog "Saved in GOAT" › Forget, `goat2 ssh forget`, `ssh.host_forget` remove the alias and pin; the GOAT server keeps running (machine forget is separate) | partial |

### 3. Agents (MCP) and CLI

| # | Capability | GOAT 1 | GOAT 2 today | Verdict |
|---|---|---|---|---|
| 3.1 | `goat_ssh_host_add` / `goat_connection_add_ssh` (needs_human for the key, fingerprints withheld) | `entries/ssh.ts:5-23`, `SshDeviceAdd.ts:60-129` | S4: `ssh.host_add` (alias `connection.add_ssh`), owner threads only; needs_trust becomes needs_human `host_trust` pointing the person to Fleet > Add a machine or `goat2 ssh add`; no hostKey, trustToken or SHA256 in agent results, no trustToken argument (`crates/goat2-host-core/src/mcp/ssh_connect.rs`) | present |
| 3.2 | `goat_ssh_host_list` incl. config aliases, optional probe | `entries/ssh.ts:110-130` | S4: `sshTargets` (target + source from ~/.ssh/config, Pen, GOAT aliases, known_hosts) beside the Pen members; no probe | partial |
| 3.3 | `goat_ssh_host_status` | `entries/ssh.ts:65-85` | `ssh.json:70` | present |
| 3.4 | `goat_ssh_host_prepare` | `entries/ssh.ts:24-44` | `ssh.json:100`, `crates/goat2-host-core/src/mcp/extra_dispatch.rs:4310` | present |
| 3.5 | `goat_ssh_host_forget` | `entries/ssh.ts:45-64` | S4: `ssh.host_forget` removes GOAT's alias and pin (no runtime stop: GOAT 2 keeps the machine in the fleet until machine.forget) | present |
| 3.6 | CLI add / hosts | `goat ssh host-add` (`apps/server/src/cli/agentSurfaceCommand.ts:96-171`) | `goat2 ssh hosts`, `goat2 ssh add <target> [--user] [--port]` (asks "Trust this key and connect? [y/N]" on a terminal; without one it returns neither key nor token), `goat2 ssh forget <alias>` | present |

### 4. Fleet page and versions

| # | Capability | GOAT 1 | GOAT 2 today | Verdict |
|---|---|---|---|---|
| 4.1 | Connect a machine from Fleet (embedded Connections + Add device) | `apps/web/src/components/fleet/FleetPage.tsx:242-262` | Fleet header "Add a machine" (`apps/web/src/fleet/FleetMode.tsx` headerAction) | present |
| 4.2 | Per-machine GOAT server version | `hostStatusView.ts:150-175`, `fleetTelemetry.ts:613-640` | S1: Fleet table Version column "GOAT <v>" (`apps/web/src/v1/seam/goat2/fleet/FleetMachinesTable.tsx` VersionCell); Settings > Machines header | present |
| 4.3 | Behind latest (Nightly-aware) per machine | `apps/web/src/versionSkew.ts:47-75`, `ConnectionEnvironmentsSection.tsx:334-364` | S1: "<v> available" under the version from the shared `fleet_update_check` (`apps/web/src/v1/seam/goat2/fleet/fleetVersions.ts`); Nightly builds read "0.1.20 Nightly 442" | present |
| 4.4 | Provider / runtime versions per machine, behind latest | `ProviderUpdateLaunchNotification.logic.ts:118-128`, `sshRuntime.ts:86` | S1: Fleet table Providers column, "Codex 0.174.0 → 0.175.0 · Claude 2.1.3", "1 update available" (FleetMachinesTable.tsx ProvidersCell) | present |
| 4.5 | Update all behind machines | `ConnectionEnvironmentsSection.tsx:655-665` | Update dialog (`fleet_update_apply`) | present |

## Plan (smallest user-visible win first)

1. S1 Fleet versions (TS only): Version column in the Fleet table from `machine.status.version` and the updater's
   `fleet_update_check` rows: "GOAT <v>", "Nightly <latest> available", provider versions in the row. Rows 4.2-4.4.
2. S2 contract (host/contracts desk, contract-first): `ssh_hosts_list`, `ssh_connect` (outcomes connected /
   needs_trust / failed with preflight steps), `ssh_forget`, host capability `sshConnect`.
3. S3 host (desk): destination parser, Include-aware alias list, host-key probe/collect/pin/refuse under
   `~/.ssh/goat2-hosts`, transport floor (`StrictHostKeyChecking=yes`), Pen invite + `host_prepare` + wait for the
   machine. Rows 1.1-1.3, 1.8-1.9, 2.5-2.6, 2.8.
4. S4 MCP `ssh.host_add` / `ssh.host_forget` / `ssh.host_list` aliases; CLI `goat2 ssh hosts|add|forget`. Rows 3.1-3.6.
5. S5 UI: Add a machine dialog in Fleet and Settings > Machines (alias picker, user/port, checklist, trust review,
   progress, result). Rows 2.1-2.4, 2.7, 4.1.
6. S6 Windows OpenSSH targets (PowerShell probe + `install-goat2-server.ps1`). Row 1.7. Password auth (1.5) is
   desktop-only in GOAT 1 and is decided after S5.

## Cycle log

- Cycle 0 (docs): this table. 28 rows: 5 present, 8 partial, 15 missing.
- Cycle 1 (S1, TS): Fleet Version and Providers columns from the shared update check; red-first screen test
  `apps/web/src/v1/seam/goat2/fleet/FleetScreen.versions.test.tsx` (3 failed before, 3 pass after). Rows 4.2-4.4 present.
  28 rows: 8 present, 5 partial, 15 missing.
- Cycle 4 (S4, branch `goat2_ssh_connect_agents`): MCP `ssh.host_add` / `ssh.host_forget` / `ssh.host_list` sshTargets and
  CLI `goat2 ssh hosts|add|forget`, red-first (host-core `mcp::ssh_connect::tests` 5 failed before, CLI
  `domains::ssh_cmd::tests` 8 failed before). Rows 3.1, 3.5, 3.6 present; 3.2 partial (no probe).
- Cycle 2 (S2 contract, desk): `ssh_hosts_list`/`ssh_connect`/`ssh_forget`, results, `host_status.sshConnect`; terra
  review R1 REQUEST_CHANGES (P1 trust binding), R2 APPROVE @ c2dab788510.
- Cycle 3 (S3 host + S5 UI): connector, pins, Add a machine dialog and entry points; terra review R1 four P1s fixed
  (pin on every use, strict jump hops, no multiplexing, transactional pin writes); R2 two P1s fixed red-first after
  the last round (shadowing stanza: `an_earlier_user_stanza_cannot_take_over_a_goat_alias` failed before; cross-process
  pin lock: `PinLock` file lock + tests), not re-reviewed.
- Cycle 4b (S6 Windows, branch `goat2_ssh_connect_windows`, merged): 10 red-first tests; terra review R1 P1 (encoded
  join command could reach errors) and P2 (identity read Pen home) fixed red-first (3 tests failed before), not
  re-reviewed.
- After cycle 4: 28 rows: 24 present, 3 partial (2.3 checklist, 2.8 forget leaves the server running, 3.2 no probe),
  1 n/a (1.5 password auth, out of scope). No row in scope is missing.
