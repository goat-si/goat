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

