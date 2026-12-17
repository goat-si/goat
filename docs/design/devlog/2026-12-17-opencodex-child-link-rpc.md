# OpenCodex Child link over Pen 2: closed peer RPC and goat2-pen forward supervision

## Goal

An OpenCodex Home can attach a machine as an ephemeral OpenCodex Child (contract `link.ephemeral/1`) without SSH:
the Home's GOAT host asks the Child machine's GOAT host over the Noise-encrypted Pen 2 peer RPC to

- `attach`: start and supervise `goat2-pen forward --node <homeNodeId> --noise <homeNoisePub> <tunnelPort> <homeListenerPort>`
  (exact identity form, PR #6226), wait until its loopback listener accepts, then run
  `ocx-child attach --link-id <id> --tunnel-port <tunnelPort> --key-stdin` with `{"apiKeyId","key"}` on stdin only;
- `detach`: run `ocx-child detach --json --expect-link <id>` and stop the supervised forward (idempotent);
- `status`: report the supervision state without any secret.

This PR is the Child (server) side and the wire. The Home-side orchestration (`ocx link issue --ephemeral`, the RPC call,
`ocx link renew`) is a later PR.

## Class

C4: a new peer RPC (public wire contract), a credential crossing Pen 2, and process supervision on a remote machine.

## Baseline & audit evidence

- Baseline `origin/goat2` `ec9365eff2` (2026-12-17); PR #6226 (`7534920c92`) added the exact forward form.
- Pattern followed: `OpencodexChildSync` — wire `crates/goat2-host-peer/src/rpc/body.rs:74`, capability
  `crates/goat2-host-peer/src/peer.rs:303`, access `crates/goat2-host-peer/src/access.rs:466-470`, stream gate and
  mutating set `crates/goat2-host-ws/src/ws/peer/rpc.rs:80,270`, handler
  `crates/goat2-host-core/src/mcp/remote_dispatch/peer_dispatch.rs:233-255`.
- `goat2-pen forward` has no `--home` flag (`pen/internal/cli/forward.go:51-120` opens state through
  `state.Open()`), so the node folder is passed with the channel's home variable (`PenChannel::home_env`,
  `crates/goat2-mesh/src/pen/home.rs:19-24`). The exact form writes no ready line, so readiness is a loopback connect.
- OpenCodex `native/ocx-child/src/cli.rs` (dev): `attach` accepts `--key-stdin` as a no-op flag and always reads
  exactly `{"apiKeyId","key"}` (deny unknown fields, 4 KiB cap) from stdin; it starts its own daemon and exits.
  `detach --json --expect-link <id>` exits 0 also when nothing is attached (NotAttached) and refuses another link.
  Key shape `ocx_data_` + 40 lower hex (`state.rs is_valid_link_token_format`); key id shape
  `relay_auth.rs is_valid_key_id`; link id `lnk_` + 16 lower hex.
- OpenCodex PR "link.ephemeral/1" (open): the Home issues with `--tunnel-port <port>` = the port the instance
  reaches the Home's link listener on, inside the instance; the answer carries `listenerPort` (Home loopback).

## Design

### Wire (`opencodex.child_link/1`)

- Capability `MESH_CAP_OPENCODEX_CHILD_LINK = "opencodex.child_link/1"`, advertised in `MESH_CAPABILITIES`.
- `PeerRpcBody::OpencodexChildLink { request: OpenCodexChildLinkRequest }` (op `opencodex_child_link`).
- `OpenCodexChildLinkRequest` in `goat2-contracts` (no TS export: peer-only), tagged `action`, camelCase,
  `deny_unknown_fields`, closed:
  - `attach { linkId, apiKeyId, key, tunnelPort, homeListenerPort }`
  - `detach { linkId }`
  - `status {}`
  No path, command, argument, node id or key of another machine is accepted: the forward target is always the
  authenticated caller.
- `OpenCodexLinkKey`: newtype validated while decoding (`ocx_data_` + 40 lower hex; the decode error never contains
  the value), redacted `Debug`, zeroized on drop, serialized only by the sender.
- Answer `OpenCodexChildLinkStatus { state: detached|attached|failed, linkId?, tunnelPort?, homeListenerPort?,
  forwardRunning, forwardPid?, forwardRestarts, lastError? }` (link details only to the owner). Refusals are
  `SurfaceResult` errors with fixed reasons: `not_allowed`, `not_pen_member`, `invalid_request`, `busy`,
  `already_attached`, `not_owner`, `tunnel_port_in_use`, `pen_missing`, `ocx_child_missing`, `forward_failed`,
  `attach_failed`, `detach_failed`, `link_mismatch`.

### Access (stricter than `OpencodexChildSync`)

1. Stream gate: `required_peer_rpc_capability` = `RemoteUpdate` (full peers only); a narrower peer gets a definite
   `not_allowed` (like `MachineDrain`), never a dropped stream.
2. Handler re-checks `RemoteUpdate`, then requires the caller to be a **bound** Pen member of this machine (its node id
   has a device binding in `PenLinks::bound_members`) whose Noise key this machine's own Pen view holds. The forward is
   started with exactly that node id and key; a request can never point the tunnel at a third machine.
3. The session records the owner (node id, device id, Noise key). `detach` from another peer is `not_owner`; `status`
   to another peer shows only the state. A later attach while a session exists is `already_attached` (detach first);
   the same owner repeating the same link id gets the current status (no second key delivery).

### Credential boundary (deliberate exception)

The link data key is the one credential GOAT carries over Pen 2 (an exception to "credentials never cross Pen 2"):
the Home issued it for this Child alone, it travels once inside the Noise-encrypted peer RPC, and the Child host hands
it to `ocx-child` on stdin and drops it. It is never written to GOAT's disk, logs, traces, errors, argv or environment,
and never returned. Captured `ocx-child`/forward output is redacted (`redact_diagnostic`), the exact key text is
replaced, and it is cut to one line. The exception is stated in this devlog and at the type and spawn site.

### Supervisor (`crates/goat2-host-service/src/service/opencodex_child_link.rs`)

- `ChildLinkSupervisor` (owned by `FleetUpdater`, accessor `child_link()`; no new `Inner` field).
- One operation at a time (`try_lock` on a single slot: a second attach/detach meanwhile is `busy`) and one session.
  `status` reads a separate snapshot and never waits for an attach.
- attach: validate; refuse when `127.0.0.1:<tunnelPort>` is taken (bind probe, loopback only); spawn the forward
  through `spawn_guard::OwnedChild` (kill on drop, Windows job, hidden console, `scrub_host_runtime_env`, pen home
  variable set, stdin/stdout null, stderr tail kept bounded); wait until the loopback port accepts while the child is
  alive (deadline 15 s; an early exit fails at once); run `ocx-child attach ... --key-stdin` (stdin piped, payload in a
  zeroizing buffer, stdin closed right after, deadline 120 s, killed on timeout). Any failure stops and reaps the
  forward before answering: no orphan.
- Forward monitor task: on an unexpected exit restarts it after an exponential backoff (1 s doubling to 60 s), at most
  5 quick failures in a row (a run of 30 s resets the count); then `failed` with the last error. A stop signal ends
  the backoff at once.
- Stop: SIGTERM, 3 s grace, then kill and reap (Windows: kill and the job).
- detach: owner check; `ocx-child detach --json --expect-link <id>` (stdin null, 60 s) when `ocx-child` is found;
  exit 0 (also NotAttached) clears the session and stops the forward; exit 5 is `link_mismatch`; any other failure is
  `detach_failed` and keeps the session so a retry works. No session and no `ocx-child`: `detached`.
- `Host::shutdown` stops the forward (the `ocx-child` daemon stays attached and retries; the Home re-attaches).
- Programs: `goat2-pen` from `pen_links::pen_binary(channel)` and the node from `goat2_host_peer::pen::pen_node`;
  `ocx-child` from the places OpenCodex plants it (`~/.local/bin`, `~/.cache/opencodex/bin`, PATH; Windows
  `link_child_files` then PATH), as the runtime probe finds it.

### Wiring

- host-peer: capability, body variant, access mapping, `is_agent_write` false.
- host-ws: `KNOWN_PEER_RPC_OPS`, mutating = attach/detach, definite refusal for narrower peers.
- host-core: `opencodex_child_link.rs` (gate, identity, programs, call into the service), a one-line arm in
  `peer_dispatch.rs`, `Host::shutdown` hook.
- No MCP tool and no UI in this PR.

## Tests (each fails before the change)

- host-peer: `RemoteUpdate` mapping (worker, voter, phone, stranger denied); decode refuses unknown actions and
  fields, a malformed key with an error that does not contain it; `Debug` of the body hides the key; capability
  advertised; not an agent write.
- host-ws: op known; attach/detach mutating, status not; a worker gets a definite `not_allowed`.
- host-service (unix, fake `goat2-pen`/`ocx-child` scripts recording argv, env and stdin; the fake forward listens
  on loopback): exact argv and pen home env; key only on stdin, never in either argv/env record or status; forward early
  exit fails and never runs `ocx-child`; `ocx-child` failure stops and reaps the forward (pid gone, port closed) and
  its stderr echoing the key is scrubbed; detach idempotent; busy / already_attached / not_owner; port in use refused
  before any spawn; forward restart after a kill.
- goat2-host (in-process peers): a worker is refused, a full peer that is not a bound Pen member is
  `not_pen_member`, malformed arguments are refused; existing `opencodex_child_sync` tests unchanged.

## Verification plan

`cargo test -p goat2-contracts -p goat2-host-peer -p goat2-host-service -p goat2-host-ws -p goat2-host-core` (focused
filters first), `cargo test -p goat2-host --test remote_dispatch_pen2 child`, `cargo clippy --all-targets -- -D
warnings` on those crates, `cargo fmt --check`, `node scripts/check-ratchets.ts`,
`node scripts/check-discipline.ts origin/goat2 HEAD`, `git diff --check`.

## Open gaps (planned, not in this PR)

- Home-side orchestration and lease renewal.
- A Child host restart ends the forward; the Home sees `detached` in `status` and re-attaches with a new generation.
- An abrupt host crash (no shutdown) can leave a `goat2-pen forward` running on unix until it is stopped; a later
  attach on the same port is then refused as `tunnel_port_in_use`.
## Plan review r1 (Astra 6.3 high, REVISE: 6 P1, 2 P2, 1 P3) and dispositions

These replace the matching parts of the design above.

1. P1 credential exception: authorized by the lane brief (owner, 2026-12-17: the link key may cross Pen 2 only inside
   the Noise RPC and reach `ocx-child` only on stdin; document the exception in this devlog and at the code). GOAT
   custody ends at the stdin write: GOAT never writes the key to its disk, logs, traces, errors, argv, env or answers.
   `ocx-child` then keeps the key in its own state on this machine (OpenCodex `state.rs write_link_key`), which its own
   `ocx-child detach` removes; that persistence is OpenCodex's, stated here and at the code.
2. P1 caller identity: the `/mesh/rpc` connection keeps the Pen delivery's proven caller (node id and Noise key of the
   session handshake). `opencodex_child_link` is served only with that proof (a WsHost method, so the in-process path
   without a delivery refuses `not_pen_member`). The handler requires: delivery caller node == authenticated peer,
   `RemoteUpdate`, the node bound to a device (`bound_device_for_node`, `resolve_bound_device` round trip,
   `is_authorized_bound_peer`, machine enabled, no identity alert for it), and this machine's current view of the node
   (`resolve_peer`) holding exactly the delivery's Noise key. The forward uses that key. The same owner check runs again
   before every forward restart and every 30 s while attached; a failed check stops the forward (`owner_revoked`).
3. P1 ownership across restart and partial attach: a non-secret record `<dataDir>/opencodex-child-link.json` (owner
   node, device, Noise key, link id, ports, phase `attaching|attached|detaching`, forward pid) is written before any
   process starts and on each phase change. At host start: `attached` restarts the forward after the owner check;
   `attaching`/`detaching` stay `uncertain` until the owner detaches. Before an attach, `ocx-child status --json` must
   say not attached (else `unmanaged_attachment`: GOAT never replaces a link it did not make). detach needs the record's
   owner and link id; exit 6 (residual) is `detach_residual` and keeps the record; exit 0 clears it.
4. P1 admission fence: attach and detach rewrite the Codex config `ocx-child` owns, so each holds this machine's new-work
   admission (`auto_update::hold_new_work`, refused `busy` with the busy count while anything works) and the
   `FleetUpdater` `child_flight` shared with the fenced Child sync, both until the `ocx-child` process has ended
   (a timeout kills and reaps it first).
5. P1 readiness and lifecycle: no bind probe or connect probe. The forward is ready only when it printed its own line
   `forwarding 127.0.0.1:<tunnelPort> -> ...` on stdout, which it writes after it listens and before it accepts
   (`pen/internal/cli/forward.go:160`); `pen/protocol/CONTRACT.md` now states this line for both forms. An exit before
   it fails the attach. Shutdown sets a closed fence under the slot (no new attach or restart), signals the monitor,
   and joins it (SIGTERM, 3 s, kill, reap). The record's forward pid lets the next start stop a forward left by a
   crashed host (only a live process whose executable name is the Pen binary's). Tests cover shutdown during
   readiness, during attach, during backoff, and the retry ceiling.
6. P1 Windows: the forward stays in `OwnedChild` (kill-on-close job). `ocx-child` runs through
   `spawn_guard::spawn_locked` with a hidden console and scrubbed env but no job, so its daemon can break away as it asks
   (`CREATE_BREAKAWAY_FROM_JOB`). NOT RUN on Windows in this lane.
7. P2 secrets: no subprocess text crosses back or reaches a log: answers and `lastError` carry fixed reasons and exit
   codes only. Tests add wrong types, duplicate fields, nested malformed requests and cloned `Debug`.
8. P2 compatibility: no sender in this PR; the Home side (later PR) sends only to a peer advertising the capability.
   `tunnelPort` and `homeListenerPort` must be 1024..=65535 before anything runs.
9. P3: trailing blank line removed.
## Plan review r2 (REVISE: r1 #1, #2, #4, #6 resolved; #3 and #5 still P1) and dispositions

3. Competing attachment and unreadable state. Before an attach GOAT reads `ocx-child connect status --json`
   (OpenCodex `cli.rs cmd_connect_status`): only `{"state":"disconnected"}` lets the attach run; `invalid`, an
   unreadable answer, a nonzero exit or `connected` (any link) is refused (`ocx_child_state_unknown` or
   `unmanaged_attachment`). `ocx-child attach` has no attach-if-absent mode (it replaces a link), so the check and the
   attach are two calls. GOAT's own link operations and Child syncs are serialized (one slot and the shared
   `child_flight`), so the remaining window is a same-user local process running `ocx-child` between the two calls;
   that actor already owns `ocx-child`'s state. After exit 0 GOAT reads `connect status` again and needs `connected`
   with this link id and tunnel port; anything else is `attach_unverified` (forward stopped, record kept as uncertain
   for the owner's detach). Host start: record `attached` plus `connect status` naming this link restarts the forward;
   `disconnected` clears the record; anything else stays uncertain. Open gap: an attach-if-absent flag in OpenCodex.
5. Orphan forward without PIDs. No PID is recorded and nothing is ever killed by PID or name. The forward runs with the
   new `goat2-pen forward --stop-on-stdin-eof` (this PR: `pen/internal/cli/forward.go`, test
   `TestForwardStopsWhenItsParentsStdinEnds`, contract paragraph): its stdin is a pipe only the host holds (made under the
   spawn lock, close-on-exec), so the host's exit or crash at any moment, also before the record exists or before the
   forward listens, ends it. On Windows the kill-on-close job ends it too. Readiness is the forward's own
   `forwarding 127.0.0.1:<tunnelPort> -> ...` stdout line, now in the contract; stdout keeps being drained. A
   `goat2-pen` older than the flag refuses it (exit 2): `forward_failed`, nothing else runs.
## Plan review r3 (REVISE: #5 resolved; #3 P1 across side-by-side hosts) and disposition

3. Two GOAT hosts of one user (Dev and Release side by side, different data folders) share the default OpenCodex
   home, and each has its own `child_flight`. Every attach and detach therefore also takes a cross-process lock keyed by
   the effective OpenCodex home that `ocx-child` uses (`$OPENCODEX_HOME`, else `<home>/.opencodex`, as
   OpenCodex `platform.rs resolve_opencodex_home`): the file
   `<home>/.cache/goat2/locks/opencodex-child-link-<first 16 hex of SHA-256 of that path>.lock`, taken with
   `File::try_lock` (flock / LockFileEx) and held from the `connect status` preflight through the attach or detach to
   the verification. A host that finds it held answers `busy`. Test: two supervisors with different record files and
   one scratch OpenCodex home; while the first attach runs, the second is `busy` and runs no process.
## Implementation (as built)

| Layer | Path | What |
|---|---|---|
| wire | `crates/goat2-contracts/src/opencodex_child_link.rs` | closed request (fixed decode error), `OpenCodexLinkKey` (redacted, zeroized), status |
| peer | `crates/goat2-host-peer/src/{peer.rs,rpc/body.rs,access.rs,rpc.rs}` | `opencodex.child_link/1`, op, `RemoteUpdate`, off-socket refusal |
| service | `crates/goat2-host-service/src/service/opencodex_child_link{.rs,/forward.rs,/ocx.rs,/record.rs}` | supervisor, owned by `FleetUpdater` (data folder from the rollout journal, hold from its `ActivityReader`, shared `child_flight`) |
| gate | `crates/goat2-host-ports/src/opencodex_child_link.rs` | proven-key owner check against `PenLinks`, programs, `serve_rpc`, restore once Pen knows its members |
| ws | `crates/goat2-host-ws/src/ws/peer/{rpc.rs,mod.rs}` | keeps the delivery's proven caller key; serves the op; restore hook in `peer_router` |
| core | 5 glue lines | `WsHost::opencodex_child_link` accessor, off-socket arm, shutdown; the Child sync's member scan moved to `PenLinks::has_bound_member` (host-mesh) |
| pen | `pen/internal/cli/forward.go`, `pen/protocol/CONTRACT.md`, `pen/main.go` | `--stop-on-stdin-eof`, the forwarding line in the contract |

The gate lives in `goat2-host-ports` (it needs only `WsHost::pen_links`, the live `PeerAccess` and the supervisor),
and host-core stays within its `host-core-src-lines` ratchet (91495 / 91495) after the Child sync's inline member scan moved to
host-mesh (same logic, covered by the host-ports test).

## Verification proofs (this lane, macOS arm64)

- Failure first (behavioural): `go test ./internal/cli -run TestForwardStopsWhenItsParentsStdinEnds` on the plumbing
  commit alone failed with `flag provided but not defined: -stop-on-stdin-eof`, then passed with the flag; `-race
  -count=3` ok.
- Mutation proofs (each reverted after): key also passed in argv -> `attach_supervises_the_exact_forward_...` FAILED;
  failed attach without stopping the forward -> `a_failed_attach_stops_its_forward_...` FAILED (orphan pid alive);
  no cross-host lock -> `one_change_at_a_time_across_hosts_...` FAILED.
- Decode hardening found by a test: a key sent as `tunnelPort` was echoed by serde's `invalid type` message; the
  request now decodes with one fixed error (`opencodex_child_link_is_closed_and_never_prints_its_key`).
- NOT RUN: Windows (the forward's job object and `ocx-child`'s job breakaway), Linux, a live two-machine attach
  against a real OpenCodex Home (the Home-side orchestration is a later PR).
- Pre-existing, unrelated: `pen/internal/daemon` `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` fails on this
  Mac (`the writer never got going`) also run alone; that package does not import `internal/cli`
  (`go list -deps -test`), so its test binary is the same as on `origin/goat2`.

## Open gaps

- Home-side orchestration (`ocx link issue --ephemeral`, sending only to peers advertising
  `opencodex.child_link/1`, `ocx link renew`) and any UI: next PR.
- OpenCodex has no attach-if-absent mode; GOAT serializes its own changes and verifies after attach (r2 disposition 3).
- An unreadable record keeps attach and detach refused until it is removed by hand.
## Code review r1 (Astra 6.3 high, REVISE at `2e294d1c8c`: 4 P1, 5 P2) and dispositions

1. P1 shutdown vs an attach or restore in flight. Shutdown sets a closing signal and `closed` under the state lock;
   a forward still getting ready gives up (`forward::start` watches the signal); an attach past readiness settles
   (bounded by its deadline) but publishes its monitor only under that same lock and only when not closed, else it
   stops its forward and keeps the record for the owner's detach. Restore publishes under the lock too. Tests:
   `shutdown_during_readiness_or_a_running_attach_keeps_no_forward`.
2. P1 stale authorization. The owner check (live `RemoteUpdate` from the current Pen session's `PeerAccess` plus the
   exact bound identity) runs again after the `connect status` preflight, after the forward is ready (before the key
   is written to stdin) and after `ocx-child attach` (before success is published). Test:
   `an_owner_that_loses_its_place_before_the_key_is_handed_on_gets_nothing` (mutation without the readiness re-check:
   FAILED).
3. P1 restore. Only an `attached` record that `connect status` reports with the same link and tunnel port gets its
   forward back; every other record (any phase, `disconnected`, another link, unreadable status) stays `uncertain`
   until the owner's detach (an interrupted OpenCodex detach removes its state before cleanup). An uncertain session
   never answers an idempotent attach as attached.
4. P1 failed detach. The forward and its monitor stop and are joined before `ocx-child detach` runs; any outcome but
   exit 0 keeps the record (`detaching`, uncertain). Test: `a_detach_that_does_not_finish_stops_the_forward_and_keeps_the_record`
   for exits 5, 6 and 1 (mutation leaving the monitor running: FAILED).
5. P2 status: owner-only details compare the whole verified identity (node, device, Noise key). Test added.
6. P2 stale access after a Pen restart: the owner check reads the host's current `PeerAccess` each time.
7. P2 healthy-uptime accounting: measured from the forward's start, not reset by owner checks.
8. P2 Windows home: the lock is keyed by `$HOME` first, then the profile, as `ocx-child` resolves it.
9. P2 test fakes: no environment dumps; they write the Pen home value and a count of `ocx_data_` matches only.
   Loaded-run proof (AGENTS.md): 50 runs of the service suite with `RUST_TEST_THREADS=4` and a busy loop on each of 15
   cores: first attempt 9/50 failed with `busy` from the OpenCodex-home lock; a fork from a concurrent spawn holds a
   copy of the lock's descriptor until it execs. The lock is now waited for up to 2 s (`HOME_LOCK_WAIT`); then 50/50
   passed.
## Code review r2 (REVISE at `2701bcd0ed`: r1 #3/#4 resolved, 3 new P1, 1 P2) and dispositions

1. P1 `attached` written before the fence; shutdown not stopping an attach's listener. The ready forward is parked in
   the session (`Session::pending`) while `ocx-child attach` runs; shutdown takes and stops it with the monitor, so the
   listener is gone when shutdown returns (test asserts it before releasing the blocked attach). The `attached` record
   is written and the monitor published in one critical section under the state lock that shutdown takes; if closed,
   the record stays `attaching` (uncertain) and restore never restarts it. Shutdown then gives admitted operations
   `stop_grace` to settle; an attach still inside `ocx-child attach` finishes by its own deadline and keeps no forward.
2. P1 detach without an owner re-check. `detach` takes the owner check; after the cross-host locks and the hold, and
   again after its forward stopped (before `ocx-child detach`), it requires the host not stopping and the owner still
   in place; once begun, a refusal keeps the record `detaching` (uncertain). Test:
   `a_detach_from_an_owner_that_lost_its_place_changes_nothing` (also: another host holding a lock -> `busy`).
3. P1 lock identity. Locks are rooted in GOAT's own resolution of this user's home (`home::host_home`, stable for
   every host of the user) and keyed by both homes `ocx-child` changes as it resolves them: `$OPENCODEX_HOME` else
   `<HOME or USERPROFILE>/.opencodex`, and `$CODEX_HOME` else `<...>/.codex`. Both locks are held.
4. P2 the monitor's pending start is no longer dropped by a select: `forward::start` takes the monitor's stop signal
   and stops and reaps its own child.
- Host-core line ratchet against the newer base (`origin/goat2` `111e7b530e`, itself at 91495 / 91495): the fleet
  member reader's inline Pen membership scan moved to `PenLinks::bound_member_relayed` (host-mesh, same logic; the
  two-host `fleet` tests, 22, pass), so the merged tree stays within the ratchet.
## Code review r3 (REVISE at `d698a44119`: r2 detach re-checks, monitor cancellation and `bound_member_relayed` resolved; 2 P1, 1 P2) and dispositions

1. P1 the parked forward was taken before the post-attach `connect status`. It now stays parked through that check and
   is taken back only inside the locked publication (or a failure handoff), where shutdown also takes it. Test:
   `shutdown_while_the_attach_is_verified_still_stops_the_forward` (the fake blocks that second status; PID and port are
   gone as soon as shutdown returns). Mutation taking it early: FAILED.
2. P1 lock identity under different `$HOME` values and symlinks. The lock is keyed by the resource: a file next to each
   home `ocx-child` changes (`<parent>/.<name>.goat2-child-link.lock`, homes as `ocx-child` resolves them). Every host
   that reaches the same home opens the same inode, whatever its `$HOME`, variables or symlinked spelling; nothing is
   hashed or canonicalized, so creating the home later changes nothing. Test: two spellings through a symlinked folder
   block each other.
3. P2 a failed final record write no longer starts the monitor: the forward stops and the attach answers
   `record_unwritable` with the record left `attaching` (uncertain).
## Code review r4 (REVISE at `5a229bfb28`: r3 #1 and the P2 resolved; 1 P1 on lock identity) and disposition

- P1 a home named through a trailing `..` (or any other alias of its final folder) got another sibling lock file. The
  lock now lives inside each home (`<home>/.goat2-child-link.lock`): every name that reaches the same directory opens
  the same inode. As `ocx-child` does (`platform.rs ensure_private_dir`), a symlinked home is refused
  (`opencodex_home_unusable`, before any process runs) and a missing one is created private (0700). One directory
  named twice is locked once (deduplicated by device and inode). Test:
  `every_name_of_one_home_takes_the_same_lock_and_a_symlinked_home_is_refused` (`o`, `o/sub/..` and a symlinked
  ancestor block each other).
## Code review r5 (REVISE at `6ecdfb46fe`: r4 resolved; 1 P1 on Windows, 2 P2) and dispositions

- P1 a missing home was created with inherited entries on Windows (the mode applies on Unix only), after which
  `ocx-child` keeps the existing folder and skips the owner-only descriptor it gives a home it creates. A missing home
  is now created with `goat2_engine_api::private_fs::create_private_dir_all` (Unix 0700; Windows the exact owner-only
  descriptor set on the creating handle and read back); an existing home keeps its permissions. Regression:
  `windows_tests::a_missing_home_is_created_owner_only` (`#[cfg(windows)]`). NOT RUN here: Windows (a cross
  `cargo check --target x86_64-pc-windows-msvc` stops in `ring`'s C build without the Windows SDK headers).
- P2 Windows identity by path text: the home's canonical path now (it exists by then), so one home under two names is
  locked once there too.
- P2 the lock file is opened without following a link (Unix `O_NOFOLLOW`, Windows `FILE_FLAG_OPEN_REPARSE_POINT`), and
  anything but a regular file is refused; on Windows any reparse point (a junction too) counts as a link, as in
  `ocx-child`'s `reject_symlink`.
- Test harness: `free_port` never hands one port to two tests of the binary (one run saw a slow fake forward lose its
  port to a parallel test).
## Code review r6 (REVISE at `569d696e3b`: r5 fixes confirmed; 1 P1) and disposition

- P1 `create_private_dir_all` also tightened folders it did not create (a recursive create accepts an existing folder,
  then `restrict_dir` changes it by path; on Windows `AlreadyExists` falls through to it too). A missing home is now
  created leaf-only: missing parents first (existing ones untouched), then the home with an exclusive create (Unix
  `mkdir` 0700; Windows `owner_acl::Pinned::create(Dir)`, the descriptor set by the creating handle). On
  `AlreadyExists` nothing is changed; the home is only checked again (folder, not a link). Test:
  `an_existing_folder_reached_through_a_missing_alias_keeps_its_permissions` (`shared` 0750 reached as
  `shared/sub/..`); with the old helper it FAILED (0750 became 0700).
## Code review r7: APPROVE at `686f828d73` (0 P0 / 0 P1)

- r6 P1 resolved: parents created separately, the home created exclusively (Unix 0700, Windows `Pinned::create`), and
  `AlreadyExists` only re-validated.
- Open P3 (fix forward, not done here): `home_lock.rs` `windows_tests` uses a temp folder without setting an explicitly
  permissive parent ACL, so it proves the exact descriptor on the new home but not the inherited-entries case by
  construction.
- Final verification on `686f828d73` (macOS arm64): `cargo test -p goat2-host-service --lib -- opencodex_child_link
  opencodex_child_sync fleet_updater` 133 passed (18 link tests); loaded run 50/50 (`RUST_TEST_THREADS=4`, 15 busy
  cores); clippy `-D warnings` on contracts, host-peer, host-service, host-mesh, host-ports, host-ws, host-core: clean;
  `cargo fmt --all --check`, `node scripts/check-ratchets.ts`, `node scripts/check-discipline.ts origin/goat2 HEAD`
  (0 findings), `git diff --check`: pass.
- NOT RUN: Windows (cross `cargo check` stops in `ring`'s C build without the Windows SDK), Linux, a live two-machine
  attach against a real OpenCodex Home, CI.
