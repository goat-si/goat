# Pen host, daemon and relay: Go to Rust opt-in migration, Phase 0 blueprint

## Goal

Replace the Go Pen 2 implementation under `pen/` (the `goat2-pen` binary: host daemon, CLI and relay server) with a Rust
implementation that ships next to it as an opt-in, selected by `GOAT_PEN_IMPL=rust`, until it has earned the default.
While Phases 1 to 3 run, the Go binary stays the default everywhere (desktop bundles, server archives, installers, fleet
updates, installed launchd/systemd/Windows services) and nothing a user runs today changes unless they set the switch.
In the end, phone, host and relay all use one Rust protocol implementation (wire, Noise, records, streams, identities,
login proofs). The phone already uses it today through `crates/goat2-mobile-transport`.

This entry is Phase 0: the design, the lane split and the gates. It changes no code. Classification of the migration
as a whole is C4 (wire protocol, authentication, persisted state, permissions, new dependencies); this document is C0.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `e7fea6aa2c` (2026-12-18). Line references below are pinned to that commit.
Evidence comes from five read-only research passes (Codex `gpt-6.3-astra`, high effort, default tier), three narrower
follow-ups, and the commands under Verification Proofs. Counts are `wc -l` physical lines.

### Inventory of `pen/`

| Package | Prod / test LOC | Role | OS-specific production files |
|---|---:|---|---|
| `internal/daemon` | 23,104 / 28,008 | The node: uplinks, admission, mesh sync, services, control socket, direct, account, phone, dashboard (59 files, plus 1,733 lines of embedded dashboard assets) | `awake_{unix,windows}`, `hidewindow_{unix,windows}`, `hostkeys_{unix,windows}` |
| `internal/relayserver` | 11,942 / 13,757 | Relay: `/healthz`, `/v1/node`, `/v1/client`, `/v2/tunnel`, rooms, mux, budgets, entitlement, quotas, metering, push, admin | `mempressure_linux` (cgroup headroom), `mempressure_other` |
| `internal/cli` | 7,039 / 10,811 | Verbs, service install (launchd, systemd user unit, Windows logon task + supervisor), relay serve flags | `browser_*`, `console_*`, `netclose_*`, `pipe_orphan_*`, `proc_*`, `relaycmd_sighup_*`, `sshconfig_*` |
| `internal/mesh` | 4,655 / 6,585 | Signed records and cards, canonical view, shared epoch, sync, joins, accounts, invites, owner | none |
| `internal/relay` | 2,830 / 3,079 | Relay client: `Conn`, `Uplink`, dial race, v2 `Tunnels`, `DirectServer` | none |
| `internal/mdns` | 2,215 / 1,538 | DNS-SD codec, advertiser, browser, mesh-filtered cache | none |
| `internal/login` | 1,950 / 1,671 | Login service client, assertions, ten proof transcripts, vouch, QR, temporary web grants | none |
| `internal/session` | 890 / 2,176 | Noise IK / IKpsk2, ML-KEM-768 hybrid, records, rekey | none |
| `internal/state` | 796 / 850 | Private dirs, channel marker, locks, atomic JSON, identity and config | `lock_*`, `private_*`, `rename_*` (flock / `LockFileEx`, 0700/0600 / user-SID DACL) |
| `internal/magicdns` | 634 / 788 | Tailscale-only names, Quad100 lookups, pinned TCP/TLS dial | none |
| `internal/pathrace` | 577 / 1,035 | Direct/relay racing, head starts, relay-winner cache | none |
| `internal/stream`, `traffic`, `wire`, `ident`, `directaddrs`, `strictjson`, `relays` | 284, 230, 212, 220, 131, 114, 74 | Stream splice + credit, counters, mux frames + ACKs, keys and ids, address answers, strict signed JSON, relay allowlists | none |
| `main.go` | 98 / 0 | Verb dispatch, compile-time channel check (`pen/main.go:60-98`) | none |
| Test support: `logintest`, `relaytest`, `netsim`, `interoptest`, `phoneoracle` | 1,491, 1,062, 453, 55, 1,476 | Fake login service, in-process relay and fleet, impairment proxy, Go phone oracle | none |
| `pen/mobile` | 5,855 / 7,967 | gomobile phone bindings; deleted by mobile lane L3-B | out of scope |

Total production Go is 68,387 lines. Without `pen/mobile` (5,855, being deleted by the mobile plan) and the test-support
packages (4,537), the code to port is about 58,000 lines. Direct third-party Go dependencies are `coder/websocket`,
`flynn/noise`, `x/crypto` (including `acme/autocert` for `relay serve`), `x/net` (`dnsmessage`) and `x/sys`
(`pen/go.mod:5-11`). Every Rust replacement except an ACME client is already in `Cargo.lock`: `tokio-tungstenite`,
`hyper`, `rustls`/`tokio-rustls`, `socket2`, `windows-sys`, `libc`/`nix`, `ed25519-dalek`, `x25519-dalek`,
`chacha20poly1305`, `blake2`, `ml-kem`, `rcgen`.

### Internal import DAG (`go list`, identical for linux, darwin, windows)

```mermaid
graph LR
  main --> cli & daemon & session & state
  cli --> daemon & relayserver & mesh & login & relay & relays & session & state & stream & traffic & wire & ident
  daemon --> mesh & login & relay & relays & session & pathrace & directaddrs & magicdns & mdns & state & stream & strictjson & traffic & wire & ident
  relayserver --> ident & strictjson & wire
  mesh --> login & relay & session & state & strictjson & wire & ident
  pathrace --> relay & session & wire
  session --> login & relay & state & wire & ident
  stream --> relay & wire
  traffic --> stream
  relays --> state & wire
  login --> ident & strictjson
  relay --> ident & wire
  state --> ident
```

`wire`, `ident`, `strictjson`, `directaddrs`, `mdns` and `magicdns` are leaves. The relay server depends only on
`wire`, `ident` and `strictjson`, so it can be ported independently of the daemon.

### How the Rust host uses `goat2-pen` today

- One resolver: `pen_binary(channel)` (`crates/goat2-host-mesh/src/pen_links/transport.rs:10`) looks for
  `goat2-pen` / `goat2-dev-pen` (plus `EXE_SUFFIX`) beside the running host, then on `PATH`, then in
  `~/.local/bin` (`:32-50`). All four consumers call it: the managed daemon and its version probe
  (`crates/goat2-host/src/pen_service.rs:65`), the peer service transport with `pipe` fallback (`:520`), the Raft dialer
  (`:591`) and the OpenCodex Child forward (`crates/goat2-host-ports/src/opencodex_child_link.rs:126`). There is no
  runtime override today; `GOAT2_PEN_BIN` is a build input of `scripts/build-dev-app.sh`.
- Managed daemon: `up --foreground --service --zero-relay-anonymous`
  (`crates/goat2-host/src/pen_supervisor/process.rs:36`), stdin/stdout null, stderr tail 4 KiB. Health is
  `{"op":"status"}` on the control socket, reading `version`, `pid`, `features` from one JSON line of at most 64 KiB
  within 2 s (`crates/goat2-host/src/pen_supervisor/probe.rs:24-86`). Restart 1-30 s, degraded after five rapid crashes.
- Version: `version` once, 2 s deadline, first trimmed line compared (`crates/goat2-host/src/pen_supervisor/external.rs:150-177`);
  release verification requires `pen <version>` (`scripts/release/verify-server-archive.ts:104-109`).
- Pipe: `pipe --node <id> --noise <pub> --home <dir> @<service>` with the exact first stderr line
  `pen-ready v1 <id> <pub>\n` within 25 s and 128 bytes, then `pen-path v1 direct <class>` or `pen-path v1 relay [<url>]`
  (`crates/goat2-mesh/src/pen/dial.rs:292-320`). Errors exit 255 (`pen/internal/cli/pipe.go:104-208`).
- Forward: `forward --node <id> --noise <pub> --stop-on-stdin-eof <tunnel-port> <home-port>`, stdout prefix
  `forwarding 127.0.0.1:<port> -> ` within 15 s, stop by closing stdin
  (`crates/goat2-host-service/src/service/opencodex_child_link/forward.rs:43-63`).
- Control socket: `<data_dir>/pen/control.sock`, AF_UNIX on every OS including Windows, one LF-terminated JSON request of
  at most 64 KiB within 10 s, 512 slots, errors `{"error":"..."}` including `unknown op "<op>"`
  (`pen/internal/daemon/control.go:185-290`). On Windows the host bridges a `socket2` AF_UNIX socket because tokio has none
  (`crates/goat2-mesh/src/pen/control_windows.rs:1-12`). The Go daemon serves 61 initial ops plus four holder ops; the
  Rust host sends 39 of them plus all four holder ops (matrix under "Control ops by phase").
- Installed services run the Go executable directly: launchd `si.goat.goat2[.dev].pen.plist`, systemd user unit
  `goat2[-dev]-pen.service`, Windows per-account logon task running `up --supervise` (`pen/install/*`,
  `pen/internal/cli/service.go:122-270`, `pen/internal/cli/service_task.go:27-148`). The host probes an external daemon
  before it spawns its own (`crates/goat2-host/src/pen_supervisor.rs:379-419`) and can rewrite installed service
  definitions to the bundled binary (`crates/goat2-host-mesh/src/pen_node.rs:338-460`).

### What the phone's Rust transport already covers

`crates/goat2-mobile-transport` (layer 0) is a byte-compatible Rust port of the client half, pinned by
`pen/conformance-vectors/0[1-6]*.json` (`crates/goat2-mobile-transport/tests/pen_conformance_vectors.rs`).

| Go surface | Rust today | Gap for a host node |
|---|---|---|
| `wire` | `src/pen/wire.rs`: close codes, 5-byte mux frames, challenge, origins, cumulative ACKs, `TunnelMuxState` | entitlement renewal strings; 1 MiB cap is the caller's job |
| `ident` | `src/pen/identity.rs`: ids, fingerprints, X25519 checks, `from_seeds`, sign/verify | loading `identity.json`; never use `from_phone_noise_key` (`:286`) for a node |
| `session` | `src/pen/noise.rs`: initiator and responder (`ResponderHandshake`, `:988`), PSK, ML-KEM, refusals, records, rekey | `SessionPayload` (`:94`) drops `assertion` and `tempWebGrant`, needed for account and browser admission |
| `stream` | `src/pen/stream.rs`: DATA/FIN/CREDIT records and window state | splice over inbound mux links and direct sockets |
| `login` | `src/pen/login.rs`: ten proof messages, assertion verify | host policy |
| `pathrace` | `src/pen/pathrace.rs`: candidate plan, schedule, `RelayWinnerCache` | runtime race is private and phone-only (`src/pen/client.rs:694`) |
| `strictjson`, `mesh`, `state`, `relayserver`, daemon | none (only a private duplicate check in `login.rs`) | everything |

`identity`, `noise`, `stream` and `wire` import nothing from `client.rs` or `svc/` (`wire` uses `identity`; `noise`
uses both; `stream` uses `wire`), so they can move to a shared crate as a unit. Since 2026-12-01, `client.rs` changed
four times and `wire.rs`, `pathrace.rs`, `mod.rs` three times each; `noise.rs`, `identity.rs`, `stream.rs`, `login.rs`
once. The Cargo package name `goat2-pen-rs` already belongs to the phone bridge
(`apps/mobile/modules/goat-pen-rs/Cargo.toml`), and scripts and CI use that name for the phone library
(`scripts/lib/mobile-goat-pen-rs.ts`, `scripts/ci-rust-tests.sh:9`).

Another TypeScript Pen client lives in `packages/pen-protocol` (web) and reads the same `pen/protocol/vectors`.
The vectors keep all three implementations honest; this plan does not change the TypeScript client.

### Mobile lanes in flight, and the files they own

L2-A/B/C/D-wire own `apps/mobile/**`, `apps/mobile/modules/goat-pen-rs/**` and
`crates/goat2-mobile-transport/src/svc/**` (`docs/design/devlog/2026-12-17-mobile-pen-services-switch.md`). L3-C moved
the Go phone oracle to `pen/internal/phoneoracle`; L3-B deletes `pen/mobile` and `apps/mobile/modules/goat-pen/go`
(`docs/design/devlog/2026-12-18-mobile-pen-l3c-phoneoracle.md`). L2-E and L3-A/D have no devlog yet; this plan
assumes they stay inside `apps/mobile/**`, `crates/goat2-mobile-transport/**`, `crates/goat2-client-ffi/**`,
`pen/mobile/**` and `pen/internal/{phoneoracle,interoptest}/**`, so all of these paths are off limits to the Pen host lanes
until the extraction gate X-1 below.

### Contract drift found while auditing (Go is the oracle, CONTRACT.md is behind)

- `pen/protocol/CONTRACT.md:832` says 128 concurrent service deliveries; Go defaults to 512, configurable to 1024
  (`pen/internal/daemon/services.go:28-51`).
- `status` returns `sessions[]` (`pen/internal/daemon/sessionmeter.go:12`), missing from `CONTRACT.md:792`.
- `service.clients` accepts an optional `signPub` pin the Rust host sends (`crates/goat2-mesh/src/pen/control.rs:418-440`),
  missing from `CONTRACT.md:860-862`.
- 19 account and revocation ops the host uses are not listed under "Ops" (`CONTRACT.md:754-788`).

The Rust port follows Go behaviour. A separate docs PR by the Pen owner brings `CONTRACT.md` up to date; Phase 1 lanes
only read it.

## Decisions

D1. **Names.** The switch is `GOAT_PEN_IMPL` (values below). The Rust executables are `goat2-pen-rust` and
`goat2-dev-pen-rust` (plus `.exe`), never `goat2-pen-rs`, because that name already means the phone library in Cargo,
scripts and CI. The crates are the `goat2-pen-*` family below. Channel protocol labels (`goat2-pen`, `goat2-dev-pen` in
Noise prologues, invite prefixes, aliases, `.goat2/pen` and `.goat2-dev/pen` homes) do not change. `GOAT_PEN_IMPL` cannot
collide with Go's own variables (`GOAT2_PEN_*` in release builds, `GOAT2_DEV_PEN_*` in Dev builds,
`pen/internal/state/names.go:76-85`) and agent-spawned processes already drop every `GOAT_PEN_*` variable
(`crates/goat2-host-kit/src/process_bg.rs:155-165`).

D2. **Channel is compiled in.** Go checks its channel at start (`pen/main.go:60-64`). `goat2-pen-cli` builds two binaries
whose `main` each fix one channel, so renaming a release binary never makes it a Dev one.

D3. **One protocol crate, extracted in steps.** `goat2-pen-proto` starts in Phase 1 as a facade: its `src/lib.rs` holds
`pub mod pen { pub use goat2_mobile_transport::pen::{identity, noise, wire, stream, login}; }` plus root aliases
(`pub use pen::{identity, noise, wire, stream, login};`), with `goat2-mobile-transport` as a direct path dependency with
`default-features = false` (the pattern of `crates/goat2-client-ffi/Cargo.toml:38`), and adds the host-only modules.
Code inside `goat2-pen-proto` reaches those modules only through its own paths (`crate::pen::noise` or `crate::noise`,
never `goat2_mobile_transport::`). At gate X-1 (start of Phase 2) the five files move to `crates/goat2-pen-proto/src/pen/`
(the same `src/pen/` depth, so their `crate::pen::*` imports and the depth-sensitive `include_str!` of the relay lists in
`wire.rs:665-666` keep working), the dependency flips, and `goat2-mobile-transport/src/pen/mod.rs` re-exports them, so
`svc/**`, `goat2-client-ffi`, `goat2-pen-rs` and `goat2-host-ws` need no edit. `pathrace` is not in the facade, because
a re-export from the phone crate could not survive the flip: P1-D ports Go's pure race planning into
`goat2-pen-net/src/pathrace/plan.rs`, pinned by `04-pathrace-selection.json` like the phone copy. That is a temporary
duplicate, removed at X-2 (after the mobile L3 lanes finish), when the plan moves into `goat2-pen-proto` and replaces the
phone copy. `client.rs` stays phone code.

D4. **No edits to Go production code in Phases 1 to 3.** `pen/**` changes are limited to new test-only files under
`pen/conformance-vectors/host/` (vector generators and a Go initiator fixture). Go bugs found by differential runs are fixed
by the Pen owner in a separate PR first, then vectors regenerate. Rust never encodes a known divergence silently.

D5. **Opt-in is host-wide and fail-closed.** All four consumers of `pen_binary` follow the switch, so a host never mixes a
Rust daemon with a Go `pipe` or `forward`, and every control-socket client goes through one implementation check
(switch contract below), so a Rust-selected host never registers with, mutates, dials through or replaces a Go daemon.
A requested but missing Rust binary means no Pen and a visible diagnostic; the host does not quietly run Go instead,
because dogfood data would then be wrong.

D6. **Rust never installs or rewrites OS services before Phase 4.** `goat2-pen-rust up` without `--foreground` exits 2,
and the host skips its service refresh while Rust is selected, so a user's installed Go service is never retargeted.

D7. **Rust writes only what Go reads.** Until the default flips, Rust writes state files in Go's exact shape (field order,
two-space indent and LF, `omitempty`, nil versus empty), adds no fields and drops unknown fields as Go does. Switching back
to Go on the same home must keep working at every step.

D7a. **Persisted security state is honoured from the first daemon build, or the home is refused.** The Rust daemon applies
the saved `pq-require` marker exactly as Go does (`pen/internal/cli/pqflag.go:35-52`, an explicit `GOAT2_PEN_PQ` wins)
from its first version. Until the account lanes (P2-G, P2-H) land, it refuses to start, before taking any lock, writing any
file or opening any socket, on a home that holds account or deletion state it cannot honour yet: `account_state.json`
with an account, `entitlement.token`, `login.json`, `account-signed-out`, `signout.pending`, `delete_intent.json`,
`account-deleted.hold` (present or unreadable, as Go fails closed at `pen/internal/daemon/daemon.go:596-602`),
`account-room-state.json`, `account-room-key.json`, `temp-web-revocations.json`, a non-empty `pending.json`, a
`joined.json` (the transitional mesh `adopt` commits, `pen/internal/daemon/ops.go:234-283`) that binds an account, or mesh
records that bind an account or lock the mesh. It exits 1 naming the file. The same check also runs on every transition
while the daemon runs: before it commits a token join (which replaces the mesh, `ops.go:220-231`), an `adopt`, a sync merge
(`pen/internal/mesh/sync.go:83-95`) or a concurrent disk merge. A transition that would bring in account binding or a
lock is not committed or published. Instead the daemon fails closed. A rejected batch may also carry a revocation
(`pen/internal/mesh/sync.go:83-95`), so the daemon cannot keep trusting the old view. It stops relay and direct admission
(direct listeners run on their own, `pen/internal/daemon/daemon.go:680-685,1095-1108`, and admit from the view,
`accept.go:51-72`), closes every live session, refuses new dials and every mutating op, and keeps only `status` (with the
reason), `stop` and `impl.yield`, so the operator can roll back to Go (Rollback). A `signout.pending` request is checked
before the first uplink and every second while the daemon runs, as Go does (`pen/internal/daemon/signout.go:12-46`). Until
P2-G, finding one puts the daemon in the same fail-closed state. This keeps
Go's guarantees from being skipped by an MVP that does not implement them: sign-out before the first uplink
(`daemon.go:670-680`), the deletion hold, and room-key rotation after a member revoke (`daemon.go:1324-1335`).

D8. **One process-level harness, in Rust.** Black-box differential tests live in `crates/goat2-pen-cli/tests/` so they can
use `CARGO_BIN_EXE_goat2-pen-rust` and build the Go oracle from the same checkout, as
`crates/goat2-mobile-transport/tests/svc_l2b_relay_interop.rs:58-68` does. Go-side additions are limited to vector
generators. The harness runs in `ci:rust-test`.

D9. **Minimum control surface per phase.** The matrix under "Control ops by phase" lists every op Go serves, which Rust
host code sends it, and the lane that ports it. Rust answers any op it lacks with Go's exact
`{"error":"unknown op \"<op>\""}` and advertises only implemented `features`. It keeps Go's framing: one request line
of at most 64 KiB read within 10 s, 5 s per reply write, 512 control slots, and a separate pool of 512 `service.dial`
slots that releases the control slot (`pen/internal/daemon/control.go:185-290`, `servicedial.go:28-43,119-120`).

D10. **Layering.** Pen crates never depend on `goat2-host*`. Host crates may later depend on `goat2-pen-proto`.
`scripts/check-layers.py` rules apply as is. The implementation selector lives in `goat2-mesh` (layer 0), next to the
channel check every control connection already runs, so every host crate sees one choice. `goat2-host-diagnostics`
(layer 2) does not read the selector; `crates/goat2-host` passes the selection and resolved path into the report.

### Control ops by phase

Go serves 61 initial ops (`pen/internal/daemon/control.go:291-590`, `boundinvite.go:76-94`) and four ops on a goat2
service registration (`clientops.go:28-33`). Rust host senders found at the baseline are listed so each lane knows which
host flows its ops unblock.

| Ops | Rust host senders today | Lane |
|---|---|---|
| `status`, `ls`, `watch`, `watch.snapshot`, `stop` | supervisor probe, `crates/goat2-host-mesh/src/identity.rs`, `code_join.rs`, `pen_links/tasks.rs`, `crates/goat2-mesh/src/pen/snapshot.rs`, host CLI status and mesh, `crates/goat2-host-mcp/src/remote_mcp_tunnel.rs`; `watch` and `stop` have none | P2-A |
| `name`, `owner`, `reconnect`, `relays`, `adopt`, `push`, `revoke`, `leave`, `join`, plain `invite`, `traffic.report` | `identity.rs` (name, owner), `machine_invite.rs` (invite, join), `crates/goat2-host-control-runtime/src/control/decommission.rs` (revoke, leave), host CLI mesh, `crates/goat2-host-ws/src/account_qr_http.rs` (revoke); `traffic.report` only in the `goat2-mesh` library | P2-B |
| `direct.set` | `crates/goat2-host-mesh/src/pen_lan.rs` | P2-F |
| `service.register` and its holder ops `service.clients`, `service.clients.vouch`, `service.invite`, `service.invite.cancel`; `service.dial`, `service.dial.direct`, `service.dial.primary` | `crates/goat2-host/src/pen_service.rs`, `crates/goat2-host-mesh/src/phones.rs`, `pen_dial.rs` | P2-E |
| bound `invite` fields, `invite.cancel`, `invite.status`, `invite.ack`; `join.code` (with `confirm`, `cancel`), `join.code.watch`, `join.code.answer`, `join.code.relay` | `code_join.rs`, `goat2-mesh` control (`join.code.relay`); bound-invite ops have none | P2-G |
| `login-bind`, `account-unbind`, `lock`, `pending`, `account.pending`, `pending.watch`, `account.pending.watch`, `approve`, `account.approve`, `deny`, `account.deny`, `account.status`, `account.login`, `account.login.complete`, `account.logout`, `entitlement.set`, `account.early_access.redeem`, `account.delete`, `account.join.cancel`, `account.join.qr.refresh`, `account.qr.inspect`, `account.qr.approve` | `crates/goat2-host-ws/src/account_*_http.rs`, `account_oauth_handoff.rs`, `crates/goat2-host-mesh/src/account_join.rs`, host CLI login, logout, status and QR join, `crates/goat2-host-core/src/mcp/remote_dispatch/fleet_hub.rs` | P2-G |
| `temp_web.list`, `temp_web.revoke`, `phone.account.pending`, `phone.account.watch`, `phone.account.answer`, `account.room.key`, `account.room.rotate`, `revoke_jwt`, `revocation_status` | `account_qr_http.rs`, `account_pending_http.rs`, `account_manage_http.rs`, `crates/goat2-host-mesh/src/phones_room_revocations.rs` | P2-H |
| `dashboard`, `dashboard-stop` | none | P2-I |

## Target architecture

| Crate (new) | Layer | Ports | Created in |
|---|---|---|---|
| `goat2-pen-proto` | 1 in Phase 1 (facade over layer-0 `goat2-mobile-transport`); 0 after X-1, when `goat2-mobile-transport` lists it in `same_layer_deps` | `wire`, `ident`, `session` (Noise), `stream` framing, `strictjson`, `login` proofs, mesh records/view/tokens, control-op types | P1-0 |
| `goat2-pen-store` | 2 | `state` (dirs, locks, atomic JSON, identity, config) and the mesh/offers/pending/forgets/versions stores | P1-0 |
| `goat2-pen-net` | 2 | `relay` client (uplink, client socket, dial race, v2 tunnels, direct listener), `stream` splice, `traffic`, `pathrace` runtime | P1-0 |
| `goat2-pen-discovery` | 2 | `mdns`, `magicdns`, `directaddrs` | P1-0 |
| `goat2-pen-node` | 3 | `daemon` | P2-0 |
| `goat2-pen-relay` | 3 | `relayserver` | P3-0 |
| `goat2-pen-cli` | 4 | `cli` + `main.go`; bins `goat2-pen-rust`, `goat2-dev-pen-rust`; the differential harness in `tests/` | P1-0 |

```mermaid
graph BT
  mt[goat2-mobile-transport L0] --> proto[goat2-pen-proto L1, L0 after X-1]
  proto --> store[goat2-pen-store L2] & net[goat2-pen-net L2] & disc[goat2-pen-discovery L2]
  store & net & disc --> node[goat2-pen-node L3]
  proto --> relay[goat2-pen-relay L3]
  node & relay --> cli[goat2-pen-cli L4: goat2-pen-rust]
```

The arrow reads "is used by". After X-1 the first edge reverses: `goat2-pen-proto` (L0) is used by
`goat2-mobile-transport` (L0, `same_layer_deps = ["goat2-pen-proto"]`).

## Host opt-in switch contract

### Selection (`crates/goat2-mesh/src/pen/impl_select.rs`, used by `pen_binary_name` and `goat2_mesh::pen::connect`)

| `GOAT_PEN_IMPL` | Executable | Behaviour |
|---|---|---|
| unset, empty, `go` | `goat2-pen` / `goat2-dev-pen` | Byte-for-byte today's resolution: same names, same order, no extra checks |
| `rust` (exact, lowercase) | `goat2-pen-rust` / `goat2-dev-pen-rust` | Same search order. Missing: Pen stays off, host log and diagnostics say `pen impl rust requested, goat2-pen-rust not found` |
| anything else | `goat2-pen` / `goat2-dev-pen` | Go, plus one warning in the host log and diagnostics naming the ignored value |

The value is read once per process. The host CLI (`goat2`) is its own process and reads its own environment; when its
choice is the default it talks to whatever daemon answers, exactly as today.

### One implementation check, on the connection that carries the request

With `rust` selected, every control connection the host opens proves, on that same connection, that a Rust daemon
accepted it, before the real request goes out. The client first sends `{"op":"status","continue":true}`. A Rust daemon
answers `status` with `"impl":"rust"` and then reads exactly one more request line on that connection, under the usual
64 KiB and 10 s limits. The connection then becomes that op's one-shot reply or stream (registration holder,
`watch.snapshot`, `service.dial*`). Go ignores the unknown `continue` key, answers `status` without `impl` and closes the
connection (`pen/internal/daemon/control.go:258-290`), so the client returns `ControlError::ImplMismatch` and has sent
nothing that changes anything. With `continue`, a Rust daemon answers a compact status (`impl`, `version`, `pid`, `features`, under 4 KiB), so the client
reads at most 64 KiB. A longer line cannot be from Rust and counts as a mismatch. No answer within the connect deadline is
`ControlError::ImplUnverified`. There is no
cache and no second connection, so a daemon replaced between check and request cannot slip in. The supervisor's health
probe on this path uses that compact answer as its status (version, pid, features) and sends no second, full `status`.

The Rust daemon enforces the other half. Until the default flips (Phase 4b), it runs an op with side effects only on a
connection opened with the `continue` check. Read-only ops (`status`, `ls`, `watch`, `watch.snapshot`) and `impl.yield`
are served to any client. Every other op from an unverified client, including `service.register`, `service.dial*`,
`stop`, joins, invites and every account op, gets `{"error":"pen impl: unverified client","code":"impl_unverified"}`
before it has any effect. Go's registration replaces an existing one before it replies
(`pen/internal/daemon/services.go:526-541`), and its dial reaches the remote node before `ready`
(`servicedial.go:169-179,219-232`). Looking at a reply would therefore be too late, so the refusal has to come first.
With the default selection
the client sends the request alone, exactly as today.

Every host path has to use this check:

- `goat2_mesh::pen::connect(node)` (`crates/goat2-mesh/src/pen/control.rs:51,79,102`), which already checks the node's
  channel and serves the supervisor probe, the service registration loop
  (`crates/goat2-host/src/pen_service.rs:169-177,323-329,435-450`), machine invites, identity, code join, account join,
  the host CLI (`crates/goat2-host-cli/src/connect/pen_control.rs:105-123`), `crates/goat2-host-ws/src/account_http.rs:180`
  and `crates/goat2-host-mcp/src/remote_mcp_tunnel.rs:858`. With `rust` selected it returns a connection on which the
  check already passed.
- The socket-first service dial in `crates/goat2-host-mesh/src/pen_dial.rs`. On Unix it opens the socket itself with
  `tokio::net::UnixStream` (`:273-276`), and it turns every connect failure or timeout into a `pipe` fallback
  (`:388-397`). With `rust` selected, P1-C routes it through the checked connection on both platforms, keeps the typed
  errors, and makes a mismatch, an unverified daemon or a verification timeout a failure, never a fallback. Tests cover
  `service.dial`, `service.dial.direct` and `service.dial.primary` against a fake Go daemon.
- Any other direct connect to `control.sock` that P1-C finds by auditing `socket_path()` callers.

`goat2-pen-rust` uses the same check for its own client verbs (`pipe`, `forward`, `ls`, `down`, `service register`). It
refuses to drive a Go daemon and exits 1 naming it. Tests include a fake daemon that is replaced between accept and the
second line, which proves nothing reaches the newcomer.

### Supervisor and service loop when `rust` is selected (`crates/goat2-host/src/pen_supervisor.rs:379-520`)

The rules apply in this order. The first match wins.

| # | Condition | Action |
|---|---|---|
| 1 | `goat2-pen-rust` not found | Pen off for this host: no spawn, no adoption, and the independent service loop (`crates/goat2-host/src/pen_service.rs:169-177`) does not start; diagnostics say `pen impl rust requested, goat2-pen-rust not found` |
| 2 | `down` or `left` marker present | Standby as today (the operator stopped Pen) |
| 3 | A daemon answers and passes the check | Adopt it. Versions are reported in diagnostics; there is no catch-up or replacement (D6). A Rust daemon older than the Rust binary is reported for the operator to restart |
| 4 | A daemon answers without `impl` (Go: often the installed service or the Windows logon task) | Mismatch standby: no spawn, no stop, no registration; `pen impl mismatch: rust requested, running daemon is go`; recheck on the probe interval |
| 5 | The socket exists but the check gets no answer in time | Unverified standby without spawning (Go treats this as absent today and may spawn a competing child) |
| 6 | Nothing answers, but a Go service is installed (launchd, systemd or Windows task) | Mismatch standby with a diagnostic: the opt-in runs on a scratch data home, or the operator removes the Go service first. The existing lookup covers launchd and systemd only (`crates/goat2-host-mesh/src/pen_node.rs:73-104`), so P1-C adds the Windows logon task lookup, following `pen/internal/cli/service.go:107` and `service_task.go:41-64` |
| 7 | Nothing answers, no marker, no installed service | Spawn `goat2-pen-rust up --foreground --service --zero-relay-anonymous` |

Service refresh and stale-service catch-up (`crates/goat2-host-mesh/src/pen_node.rs:338`,
`crates/goat2-host/src/pen_supervisor/external.rs:19-145`) never run while `rust` is selected (D6). The service loop
registers only with a daemon that passed the check.

### On the default path

With the default selection the host sends no new request. A Rust daemon marks itself in the replies that default-path
consumers already read: `"impl":"rust"` is the first member of its `status` reply, and it appears in every
`watch.snapshot` frame, in the `t=registered` reply of `service.register` and in the `t=ready` reply of `service.dial*`.
Go sends `impl` nowhere (`pen/internal/daemon/control.go:594-626`, `snapshot.go:11-50`), and its `status` encoding
starts with `nodeId`. So every rule below fires only for a Rust daemon, and Go daemons see exactly today's behaviour.

- **Supervisor** (`pen_supervisor.rs`, external-daemon handling). A `status` that carries `impl` with any value but `go`
  starts the rollback branch before any version comparison, so a `pen dev` build or an incomparable version cannot skip
  it. The probe keeps its 64 KiB cap (`crates/goat2-host/src/pen_supervisor/probe.rs:42-52`). When a reply hits the cap,
  the probe looks at the bytes it has: if they start with `{"impl":"rust"`, it reports a Rust daemon. Otherwise it fails
  as today. A Rust daemon with many sessions is therefore never mistaken for an absent one, so the host never spawns a
  competing Go child.
- **Rollback branch.** The supervisor sends the Rust-only `impl.yield`, which stops the daemon without writing the `down`
  marker. Go's `stop` writes it (`control.go:335-342`), and that marker would keep the default supervisor in standby
  (`crates/goat2-host-peer/src/pen.rs:44-46`). The supervisor waits up to the graceful 5 s for the socket to go away, then
  continues as if nothing answered: it spawns Go or waits for the installed service, as today. If the yield fails, the host
  stays in standby, does not adopt the daemon, and diagnostics name `goat2-pen-rust yield`.
- **Service loop and dialing.** A default-path host never opens a verified connection, so a Rust leftover refuses its
  registrations and dials before they have any effect (`impl_unverified`, above), even if the daemon was replaced after
  the last snapshot or probe. The host treats that code as a typed refusal: the service loop ends its session and holds
  off, and the dial fails without `pipe` fallback. Go never sends that code. For an early hold-off, the watch loop (`run_watch`,
  `crates/goat2-mesh/src/pen/snapshot.rs:253-274`) looks for the marker in each raw frame before it parses and publishes it.
  The public `Snapshot` struct (`:42-60`) stays unchanged, so the exhaustive initializers in
  `crates/goat2-host-mesh/src/pen_lan.rs:245-257` and `crates/goat2-host/src/pen_service/tests.rs:1402-1441` keep compiling.
  A marked frame, including the first one after a watch reopens, ends the watch with a typed mismatch and is never
  published, and the service loop (`crates/goat2-host/src/pen_service.rs:388-405`) ends its session. The `pipe` fallback
  is also paused while the supervisor reports a Rust daemon. Everything resumes when a Go daemon answers. Nothing is
  registered with or dialed through a Rust leftover, whether the yield is still running or has failed.

Tests cover `pen dev` and unversioned builds, a Rust `status` larger than 64 KiB (identified, no spawn), a Rust daemon that
refuses `impl.yield` and records every op it receives (it gets no registration and no dial), a Go daemon replaced by a
Rust one after the initial snapshot and before the registration and the dial (both refused before any effect, inside
the interval before the next supervisor probe), a surviving external Rust
daemon, and Windows. The existing Go suites of the supervisor, service loop and dial must pass unchanged.

### Rollback

1. Unset `GOAT_PEN_IMPL` (or set `go`) and restart the host.
2. The host-managed Rust daemon stops with the host as Go's does. A Rust daemon that survived (a host crash, or one started
   by hand) is yielded by the default host on every OS through `impl.yield`. By hand, the command is `goat2-pen-rust yield`,
   which never writes `down`. `goat2-pen-rust down` is Go's `down` and leaves the marker that keeps Pen stopped.
3. Rust never installed a service (D6), so launchd, systemd and the Windows logon task still point at Go.
4. The data home needs no conversion (D7), and Go starts on it. T1 proves that in every phase.

### What `goat2-pen-rust` must reproduce (Go is the oracle)

| Surface | Contract |
|---|---|
| `version` | `pen <version>\n` on stdout, exit 0, same version string as the Go build of that release |
| Usage | Missing verb: usage on stderr, exit 2. Unknown verb: `pen: unknown command "<verb>"` plus usage, exit 2. Verbs not yet ported: `pen: <verb> is not supported by goat2-pen-rust yet`, exit 2 |
| Exit codes | Default 0 success, 1 operational failure with `pen: <error>` on stderr, 2 usage. `pipe`: 255 on any error. `forward`: 0 on EOF or signal, 1 invalid values, 2 missing or duplicate flags, 255 watched revocation. `service register`: 0 released, 1 daemon gone, 2 setup/input, 3 replaced. `up --service` manager refusals: 0 |
| Global flag | `--require-pq` accepted anywhere and stripped before dispatch; `GOAT2_PEN_PQ` read as in Go |
| `up --foreground --service --zero-relay-anonymous` | Applies the saved `pq-require` marker and refuses homes it cannot honour (D7a) before anything else; runs until `stop` op or SIGINT/SIGTERM; writes `ready\n` to an inherited ready descriptor when given; holds `daemon.lock`; binds `control.sock` (private; Windows user DACL through `socket2` + `windows-sys`) |
| `pipe` | Both forms; for `@service` the exact `pen-ready v1 <id> <pub>\n` and `pen-path v1 ...\n` pair in one write before reading stdin; TCP form prints no ready line |
| `forward` | Both forms; `forwarding 127.0.0.1:<local> -> <name>:<port> (Ctrl-C stops)\n` once before accept; `--stop-on-stdin-eof` |
| `service register NAME --port P` | Key on the first stdin line; `pen-service v1 registered <name> <id>\n`, then JSONL |
| Control socket | Framing, limits and error shapes above. Rust-only additions, none of which Go needs: `"impl":"rust"` as the first member of `status` and in every `watch.snapshot` frame, `t=registered` and `t=ready` reply (today's host ignores unknown keys); `"continue":true` on `status` gets a compact reply and keeps the connection for one more request; ops with side effects run only on such verified connections, and others get `code: impl_unverified` before any effect (until Phase 4b); `impl.yield` stops the daemon without writing `down` |
| Rust-only verb | `yield`: sends `impl.yield` to this home's daemon (rollback); not in Go's usage text, so `help` stays byte-equal |
| State | `<home>/pen` layout and formats under P1-B; `daemon.lock` and `state.lock` interoperate with Go both ways |

### Tests that pin the default path

For env unset, empty and `go`: the resolver returns the same paths as the old function for the same inputs; `connect`
and `pen_dial` send the caller's request alone, with the same fallback as today; the supervisor adopts, spawns, waits in
standby and catches up exactly as before for a daemon without `impl`, including a Go `status` over 64 KiB (it fails as
today); the service loop and dial behave as today for Go snapshots and replies. For `rust`, with a fake daemon that answers as Go and
with the Rust binary present and absent, the fake receives only `{"op":"status","continue":true}` and sees no
registration, mutation, dial, spawn or stop. Each row of the supervisor precedence table has its own test. These fakes
follow the AGENTS.md fake-child rule.

## Differential conformance and regression gates

Go `goat2-pen` built from the same checkout is the oracle in every phase. Divergence is a Rust bug unless the Pen owner
first fixes Go (D4).

| Tier | What is compared | How | Byte-exact or semantic |
|---|---|---|---|
| T0 vectors | Pure functions: handshakes, frames, ACKs, tokens, records, views, proofs, mDNS packets, address answers | Existing `pen/conformance-vectors/*.json` and `pen/protocol/vectors/*.json`, plus new seeded corpora written by `go test ./conformance-vectors/host -update-host-vectors` (one flag, defined once by P1-0; the existing `-update-conformance` belongs to the parent package, `pen/conformance-vectors/conformance_test.go:40`) | Byte-exact |
| T1 state | Data homes | Go-written fixture homes are loaded and saved by Rust and read back by Go (`identity --json`, offline `ls --json`), and the reverse; lock interop both ways | Byte-exact files Go would rewrite; semantic for `ls` |
| T2 CLI | Verb output and exit codes | Same argv against both binaries in fresh scratch homes, scenario files under `crates/goat2-pen-cli/tests/scenarios/` | Byte-exact for `version`, `help`, `identity --json`, ready/path/forwarding/registered lines; semantic elsewhere |
| T3 control | Control-op replies and streams | The same op transcript replayed against a Go and a Rust daemon (over verified connections for Rust); ids, times, pids, ports masked; plus the refusal of every side-effect op from an unverified client | Key sets and types exact, deterministic values equal; the only allowed differences are the Rust-only additions in the contract table |
| T4 wire | Live sessions | Rust initiator to Go responder and the reverse (kinds session, join, account; PQ prefer, require, off; refusals `unlisted`, `unregistered`); Go daemon via Rust relay and Rust daemon via Go relay; v2 tunnels on and off; `netsim` impairment | Decoded frame sequences, close codes, bytes delivered |
| T5 mixed mesh | Two and three nodes | Topologies Go-Go (baseline), Go-Rust, Rust-Go, Rust-Rust run the same scenario; outputs compared to the Go-Go run | Converged `ls --json` views equal, scenario outputs equal |
| T6 load | Relay | Same synthetic load against Go and Rust relays | Thresholds in Phase 3 |

Live differential tests follow the AGENTS.md rule for fake children: wait (bounded) for the child's ready line before
arming any deadline, never sleep then read, scrub host variables with `goat2_engine_api::process::scrub_host_runtime_env`,
and use a fresh scratch data home per test. Flake proofs run on an idle lane machine, never on the owner's laptop.

Default-path guards for Phases 1 to 3:

- No change to `pen/**` production Go, `pen/install/**`, `pen/scripts/**`, release scripts and workflows, server
  archives, installers or fleet targets. A PR touching them outside Phase 4 is out of scope by definition.
- The resolver test above and the unchanged `crates/goat2-host/src/pen_supervisor/tests.rs` and
  `crates/goat2-host-mesh/src/pen_links_tests.rs` suites pass on every Phase 1 to 3 PR that touches host files.
- The Go suites keep running as they do today (`ci:pen` and the release-cut full run).
- Release artifacts contain no `goat2-pen-rust` until Phase 4a, so `verify-release-artifacts.ts` and
  `verify-server-archive.ts` keep their exact membership checks unchanged.

Windows needs native runs. The `ci:windows` lane only cross-checks (`.github/workflows/ci.yml:1403-1416`), and native
Windows tests cover four engine crates (`:311-325,356-363`). Lock interop, DACL enforcement, AF_UNIX framing and shutdown
have to run on Windows itself. Coordinator item C-2 adds a native Windows job for the `goat2-pen-*` crates and the
host-switch tests. Until it exists, P1-B and P1-C record their Windows proofs from a native Windows lane machine in their
PR bodies.

## Phase 1: shared core, opt-in loader, harness (parallel now)

### P1-0 scaffold (sequential, first, one small PR)

Creates the five Phase 1 crates (edition and lints from the workspace) with manifests, layer metadata, every third-party
dependency the lanes need (so that `Cargo.lock` changes once) and `src/lib.rs` module lists. Lane-owned modules start as
files that hold only a doc comment naming their owner and the Go package they port. The one working piece is the P1-A facade
of D3: the `pub mod pen` re-exports and root aliases in `goat2-pen-proto`, over a direct path dependency on
`goat2-mobile-transport` with `default-features = false`, so P1-B and P1-D can build on `identity`, `noise`, `wire`,
`stream` and `login` from day one. The facade signatures are the phone crate's current public API, frozen for Phase 1.
Also adds `pen/conformance-vectors/host/doc.go` and `flags_test.go` (the Go package for new vectors and its single
`-update-host-vectors` flag; two lanes declaring flags in one Go package would panic). It also maps
`pen/conformance-vectors/host/` and the ported `pen/internal/*` packages to the new crates in
`scripts/ci-select-rust-crates.py` and its test. There is no binary and no host change.
Gate: `cargo check -p` each new crate; `python3 scripts/check-layers.py --manifests`; `pnpm check:ratchets`;
`python3 scripts/ci-select-rust-crates.test.py`; `cargo tree -p goat2-pen-net` free of `goat2-host`;
`cargo tree -p goat2-pen-proto -e features` without `quinn`; and `cargo tree --workspace -e features -i quinn`
the same as on the base.
Before P1-0 is dispatched, the coordinator confirms with the mobile coordinator that no mobile PR in flight edits
`Cargo.lock` or `scripts/ci-select-rust-crates.py`. Mobile lanes changed both before
(`docs/design/devlog/2026-12-17-mobile-pen-l2a-core-services.md:61`,
`docs/design/devlog/2026-12-18-mobile-pen-l3c-phoneoracle.md:31`). Lanes branch from `goat2` after P1-0 lands. Because
the module lists are shared, no lane edits `lib.rs`, `Cargo.toml` or `Cargo.lock`. A new dependency after P1-0 is an
exception that the coordinator approves one at a time. The lane that gets it merges `goat2` and regenerates the lock in its
own PR.

### Lanes P1-A to P1-E (parallel, zero shared files)

| Lane | Owns (only these) | Ports | Gate (proof commands) |
|---|---|---|---|
| **P1-A proto** | `crates/goat2-pen-proto/src/**` except `lib.rs` (P1-0), `strictjson.rs` and `mesh/**`; `crates/goat2-pen-proto/tests/proto_*.rs`; `pen/conformance-vectors/host/proto_test.go`, `proto-*.json`, `cmd/initiator/**` | Host-side modules over the P1-0 facade (D3); PQ policy values (`prefer`, `require`, `off`, and the saved-marker rule of D7a as a pure function); uplink challenge answer from a node identity; `auth:<seq>:<token>` renewal strings; sans-IO responder policy over `ResponderHandshake` (kind dispatch session/join/account, PSK by callback, explained refusals, PQ bookkeeping, deadlines as values); invite, bound-invite, service-invite and pairing token codecs; node identity from `{signSeed, noisePriv}`; serde types for every control op and Go's error shape | `cargo test -p goat2-pen-proto`: every existing vector file that covers its modules (`01`, `02`, `03`, `05`, `identity`, `session`, `servicepair`, `service`, `stream`, `relay`, `token`, `login`) plus new responder vectors; T4 Go initiator (`cmd/initiator`) to Rust responder for all kinds, PQ modes and refusals; a recorded mutation (one PSK byte) that the vectors catch |
| **P1-B store + mesh** | `crates/goat2-pen-store/**`; `crates/goat2-pen-proto/src/strictjson.rs`, `src/mesh/**`, `tests/mesh_*.rs`; `pen/conformance-vectors/host/{state,mesh}_test.go`, `testdata/**`, `mesh-*.json` | `strictjson`; signed records and cards, canonical order, view, shared epoch, counters/prev/forks; state dir (private 0700/0600 or user DACL, channel marker by hard link, `left`/`down`, `state.lock`, `daemon.lock`, atomic write with the Windows 2 s retry); `identity.json`, `config.json`, `mesh.json` (verify on load, merge with concurrent disk writes under the lock), `offers.json`, `pending.json`, `forgets.json`, `versions.json` codecs; the `pq-require` marker; the D7a check that lists the account and deletion state a home holds | T0 `mesh.json`, `owner.json` and a seeded Go corpus of at least 500 record sets (forks, revokes, epochs) with byte-equal views; T1 Go homes to Rust and back with byte-equal rewrites and unchanged Go `identity --json` and offline `ls --json`; lock interop both ways on Linux and macOS and on native Windows; permissions as Go does them (`pen/internal/state/state.go:42-58`, `private_unix.go:7`): an existing home is restricted to 0700 (repair, not refusal), a home that cannot be restricted is an error, and the other channel's default home is refused before any write; D7a fixtures for every listed file, each refused before any lock, write or socket |
| **P1-C CLI + host switch + harness** | `crates/goat2-pen-cli/**`; new `crates/goat2-mesh/src/pen/impl_select.rs` and its tests, the `connect` check and the `impl_unverified` handling in `crates/goat2-mesh/src/pen/control.rs` (+ `control_windows.rs` if needed) and its `mod.rs` line, the marker check in `run_watch` of `crates/goat2-mesh/src/pen/snapshot.rs` (the `Snapshot` struct unchanged) and their tests; `pen_binary_name` in `crates/goat2-host-mesh/src/pen_links/transport.rs`; the refresh guard and the Windows task lookup in `crates/goat2-host-mesh/src/pen_node.rs`; the checked connection and no-fallback rule in `crates/goat2-host-mesh/src/pen_dial.rs`; `crates/goat2-host/src/pen_supervisor.rs` and `pen_supervisor/{probe,external}.rs`; the service-loop gate in `crates/goat2-host/src/pen_service.rs`; the selection field passed from `crates/goat2-host` into `crates/goat2-host-diagnostics/src/host_diagnostics.rs` (D10) | Both bins; `version`, `help`, usage and exit-code framework, `--require-pq`, channel check; `identity [--json]` once P1-B lands; the whole switch contract above (selection, the same-connection check, supervisor precedence, the default-path `impl.yield` branch, rollback); the Rust-only `continue`, `impl.yield` and `yield` on the Rust side; the harness (Go oracle build, scratch homes, scenario runner, normalizers) | The default-path pins and the fake-Go-daemon tests of the switch contract (ready-first, no fixed sleeps); resolver table test (unset, empty, `go`, `rust`, other; present and missing binaries); `cargo test -p goat2-mesh -p goat2-host-mesh -p goat2-host-diagnostics` and `cargo test -p goat2-host --lib pen_supervisor` green; native Windows run of the `connect` check; T2 scenarios against Go for `version`, `help`, usage errors, `identity --json` |
| **P1-D net** | `crates/goat2-pen-net/**`; `pen/conformance-vectors/host/net_test.go`, `net-*.json` | `Conn` (message send/recv/close codes, queue limit 1 to 16 MiB), `Uplink` (`/v1/node` auth within 10 s, ping 30 s, watchdog twice the interval, backoff 500 ms to 30 s with half-to-full jitter and reset after 10 s, separate 4409 backoff 10 to 60 s with reset after 120 s, in-band renewal, state/pong/replaced events), client socket and dial race, v2 `Tunnels` pool (idle 30 s, unsupported 1 h, stale 45 s), ACK every 64 KiB, direct listener mechanics and rate limits, stream splice with credit, traffic meter and window, path race: the pure plan in `src/pathrace/plan.rs` (D3) and the runtime (100/150/250 ms head starts, winner cache, authenticated refusal) | Against a Go `relay serve --plain` child: auth success and 4403, replacement 4409, 10 MiB transfer with no 4402, 1 MiB cap 1009, pending first message limit, v2 on and off with fallback; backoff and timers under an injected clock checked against a constants table with Go `path:line`; `stream.json` and `04-pathrace-selection.json`; Rust dial through the Go relay to a Go daemon's registered echo service |
| **P1-E discovery** | `crates/goat2-pen-discovery/**`; `pen/conformance-vectors/host/discovery_test.go`, `discovery-*.json` | mDNS codec, advertiser (224.0.0.251:5353, TTL 120 s, announce at TTL/2), browser (2 s burst, passive 30 s, requery gap 250 ms, 8 candidates), mesh-filtered cache (TTL clamp 240 s, goodbye hold 1 s); MagicDNS name rules, Quad100 lookup with its own DNS message codec, pinned TCP/TLS dial; `directaddrs` answers (`{v,addrs,relays?}`, at most 1,024 bytes and 16 canonical addresses) | Go-generated corpus of announcements, goodbyes, queries, compression and malformed packets: Rust decodes equal and encodes byte-equal; live multicast Go advertiser to Rust browser and back on Linux and macOS (off on Windows, as in Go); MagicDNS and `directaddrs` vectors |

Dependencies between lanes are on APIs, not files. P1-B and P1-D use the facade modules, which exist from P1-0
because they are re-exports. P1-C applies P1-B's D7a check in `up` once P1-B lands. P1-C's `identity` verb waits for P1-B. P1-E is independent and can fold into P1-D if fewer
lanes are available.

Files every Phase 1 lane must not touch: `pen/**` outside its own `pen/conformance-vectors/host/` files,
`pen/protocol/CONTRACT.md`, `crates/goat2-mobile-transport/**`, `crates/goat2-client-ffi/**`, `apps/mobile/**`
(including `modules/goat-pen-rs`), `crates/goat2-mesh/**` except the P1-C files named above, `crates/goat2-host-service/**`, `packages/pen-protocol/**`,
`scripts/release/**`, `scripts/build-dev-app.sh`, `.github/workflows/**`, root `Cargo.toml`, and any other lane's files.
The coordinator's C-2 PR (the native Windows job) is the one workflow change in Phases 1 to 3; it is not a lane.

Phase 1 exit: P1-0 to P1-E merged; T0 to T2 green; the switch shipped with the default proven unchanged; the X-1
preconditions checked.

## Phase 2: the node (daemon) and mixed meshes

**X-1 extraction (first, parallel with P2-0).** Preconditions: no open PR touches
`crates/goat2-mobile-transport/src/pen/{identity,noise,wire,stream,login,session,mod}.rs` or its `Cargo.toml` (checked
from the PR file lists), and the mobile coordinator agrees to a one-day freeze on those eight paths. The PR moves the five
files with `git mv` to `crates/goat2-pen-proto/src/pen/` (rename similarity 100% in `git diff -M --stat`; the same depth
keeps `crate::pen::*` imports and the `include_str!` paths valid), replaces the Phase 1 facade with the moved modules
behind the same `pen` module and root aliases, flips the dependency and layers (D3), and re-exports from
`goat2-mobile-transport/src/pen/mod.rs`. Proof: `cargo test -p goat2-pen-proto -p goat2-mobile-transport
-p goat2-client-ffi -p goat2-pen-rs -p goat2-host-ws` plus every Phase 1 crate, check-layers, and an empty diff of every
downstream file. A separate PR right after X-1, agreed with the mobile owner, adds `assertion` and `tempWebGrant` to
`SessionPayload` with Go's mutual-exclusion rule and updates the exhaustive initializer in the phone's
`src/pen/session.rs:137-147`, for P2-G and P2-H.

**P2-0 scaffold** creates `goat2-pen-node` with one directory per lane and one verb file per CLI command in
`goat2-pen-cli`, and the P2-A integrator owns `mod.rs`, the manifest and CLI wiring from then on.

| Lane | Owns in `goat2-pen-node` | Go source |
|---|---|---|
| P2-A runtime + control | `runtime/`, `control/` | `daemon.go` options, run, stop and lock, with the D7a refusal and the saved PQ policy applied first; `control.go` (framing, slots, error shapes of D9); `snapshot.go`; `up`, `down`, `ls` verbs |
| P2-B membership | `membership/` | single writer of the mesh store, view, invites, hello/versions, push and sync, join by token, revoke, leave, adopt, name, owner (`ops.go`, `push.go`, `presence.go`, `versions.go`), with the D7a transition check on every commit; plain `invite` only, with Go's bound-op detection (`pen/internal/daemon/boundinvite.go:76-93`, `control.go:282-289`) kept so a request carrying `subject`, `mintId` or `expiresAt`, even null, is refused until P2-G and never becomes a plain invite |
| P2-C links | `links/` | uplink slots, reach, wake (5 s poll, jump over 10 s), relay recovery (three failed checks over 30 s), renewal (`reach.go`, `relayrecovery.go`, `uplink_renew.go`, `wake.go`); the `relay add`, `rm`, `ls` and `download` verbs (`pen/internal/cli/relaycmd.go:37-56`) |
| P2-D sessions | `sessions/` | admission and responder, outgoing path race, session meter, TCP/mesh/join dispatch (`accept.go`, `race.go`, `sessionmeter.go`, `traffic.go`) |
| P2-E services | `services/` | `service.register` holder (queue 16, 4,096-byte lines), PENSVC/1 delivery (nonce, HMAC, identity line), `service.dial*` (512 slots, 1 MiB frames), `pipe`, `forward`, `service` verbs |
| P2-F discovery | `discovery/` | direct listener on/off, LAN addresses, tailnet serve, mDNS candidates, signed `addrs` (`direct.go`, `addrs.go`, `lanaddrs.go`, `serve.go`, `mdns.go`) |
| P2-G account (2b) | `account/` | login, entitlement refresh, pending and approvals, QR, code join and rendezvous, vouch, forgets, sign-out, delete |
| P2-H phone and browser (2b) | `clients/` | client admission, phone slots, account phone admission, room keys, owner lineage, revocation cache and stream, temporary web |
| P2-I dashboard (2b) | `dashboard/` | dashboard server reusing `pen/internal/daemon/dashboard/*` assets by `include_str!`, `ssh-config`, host keys |

Order: P2-A lands its contracts first (daemon struct, event bus for merge, revoke, link change and shutdown so network waits
never hold a view lock), then B to F run in parallel, integrating A+B+C, then D+E, then F; G, H, I follow.

**Gate G2 (MVP, two hosts, Go and Rust mixed).** Isolated homes, a Go relay that permits anonymous uplinks. Run under all
four topologies and compare with Go-Go: Go invites and Rust joins (and the reverse) with restart from the saved home; `ls
--json` converges on both; sync both ways after name and owner changes; a service registered on each side is reached with
`pipe @service` and `forward` from the other with identical ready, path and forwarding lines; revoke closes live streams
with 4401 and propagates; leave; uplink failover between two relays and back; wake after a forced clock jump; direct
LAN path chosen over relay when enabled; a home with `pq-require` refuses a classical session; a home with any D7a file is
refused. Then the Go daemon scenarios that only need a socket or a process, ported to the harness: first
`pen/internal/daemon/daemon_test.go:206,227,268,285,308,356,623,703,735`,
`services_test.go:210,254,297,445,461,492,528`, `servicedial_test.go:142,211,235,350,523` and the raw holder client of
`clientops_test.go:25-65,109,263,277,289`. Then two GOAT Dev hosts on scratch data homes, one with `GOAT_PEN_IMPL=rust`,
start a thread on each other over Pen. G2 also checks that a bound-invite request is refused without effect, and that a sync batch carrying an account binding
and a revocation, received while a direct session is live, puts the Rust node in the fail-closed state of D7a: the live
session is closed, and no relay or direct admission, dial or mutation follows.

**Gate G2b (Phase 2b).** The account flows against the Go `logintest` service run as a process; phone admission by the Rust
node (pairing and listed-phone admission, `pen/internal/daemon/accept.go:109-183`, `clients.go:258-261`) with the phone
transport and `phoneoracle`; Go-Rust-Go state round trips of every account file; then the shared simulator pairs to the
Rust host through coordinator item C-1. `scripts/mobile-paired-e2e.ts` today drops `GOAT_PEN_IMPL` and builds the Go Dev
binary (`:278-290,477-493,640`), so C-1 adds a Rust mode that stages `goat2-dev-pen-rust` and asserts `status.impl` before
pairing.

## Phase 3: the relay server

**P3-0 scaffold** creates `goat2-pen-relay` with directories `transport/`, `budget/`, `room/`, `tunnel/`, `policy/`,
`accounting/`, `extensions/`, `serve/`, and the `relay serve` and `relay check` verb files (the other `relay` verbs belong to P2-C).

| Lane | Owns | Scope |
|---|---|---|
| P3-A | `transport/`, `budget/`, `room/` | hyper upgrade + tokio-tungstenite with explicit message limits; `/healthz`, `/v1/node`, `/v1/client`; challenge; rooms, SID allocation, pending and active limits, eviction, ACK accounting, fairness and queue budgets, idle and write timers |
| P3-B | `tunnel/` | `/v2/tunnel`: SID remapping, OPEN buckets (128 burst, 64/s; rejected bucket 16, 1/s), per-stream refusal, teardown |
| P3-C | `policy/`, `accounting/` | entitlement JWT, renewal, revocation, owner lineage, WS tickets, multitenancy; quotas, meter state, observe, traffic JSONL |
| P3-D | `serve/`, `extensions/` | TLS (static, ACME, plain on loopback), admin listener, drain, cgroup memory pressure; account rooms and push providers |
| P3-E | `crates/goat2-pen-cli/tests/relay_load*` | load and soak harness |

ACME needs a new dependency (candidate `instant-acme`, TLS-ALPN-01); it gets the C4 new-dependency review in P3-D.

**Gate G3.** The 27 `pen/internal/relayserver/relayserver_test.go` cases rerun against a relay URL, starting with those
that need only the URL (`:239,293,320,691`), then those that need wire readiness
(`:267,330,350,367,382,418,442,462,491,510,528,539,658`), then the v2 cases of
`quota_tunnel_scale_internal_test.go:229,275,366`; a Go daemon fleet through a Rust relay running the full G2 scenario set and `relaytest.Fleet` (40 peers); the
phone transport's relay tests through a Rust relay once the mobile owner adds a relay-binary override to their tests; load
of 1,200 sessions over 1,000 rooms with Rust throughput at least 95% of Go, added p99 latency at most 110% of Go, peak RSS
at most Go's, identical close-code histograms in scripted faults and all counters back to zero after drain. Then a
canary relay at a separate origin (not in the embedded allowlists; dogfood nodes add it with `relay add`) for two weeks,
with traffic logs and meter totals within 0.5% of a Go relay carrying the same nodes.

## Phase 4: dogfood, default, removal

4a. **Packaging, still opt-in.** A separate build input (`GOAT2_PEN_RUST_BIN`) and destination add `goat2-pen-rust` beside
`goat2-pen` in desktop bundles and server archives, with the same signing, architecture, mode and version checks, and
separate install-rust scripts and checksum files for standalone downloads. Never reuse `GOAT2_PEN_BIN`. A Labs setting
in Settings > System > Machines writes the host's Pen implementation choice (the environment variable still wins). Rust gains
`up` service installation behind the same choice. Rings: owner machines, lane machines, then the fleet.

4b. **Default flip.** Criteria: four weeks of dogfood on macOS, Linux and Windows; no open P0 or P1; T0 to T5 green on every
`goat2` merge for 14 days; zero supervisor crash latches; Go-Rust-Go state round trips on each OS; `installcheck.sh` and
`installcheck.ps1` passing with the Rust build; the relay canary criteria met; mobile L3 complete. Mechanism: the release
ships the Rust bytes as `goat2-pen` and the Go bytes as `goat2-pen-go` for one release, and `GOAT_PEN_IMPL=go` selects
`goat2-pen-go`. Installed services, fleet aliases and installers keep working because the executable name they reference
stays `goat2-pen`.

4c. **Removing Go.** After two releases on the Rust default with no rollback use and the owner's decision: freeze the final
vectors and recorded control transcripts into `pen/protocol/vectors`, keep `pen/protocol/` (CONTRACT and vectors) as the
language-neutral spec, retire the Go oracle steps of the harness, then delete the Go packages, `goat2-pen-go` and the
`Pen (Go)` CI lane.

## Risks

| Risk | Guard |
|---|---|
| A Rust-selected host uses a running Go daemon | The `connect` check and the supervisor states: no adoption, registration, dial, spawn or kill |
| A default host keeps a Rust daemon left from an opt-in session | The default-path `impl.yield` branch, independent of versions, and the rollback steps |
| The MVP skips persisted security state | D7a: saved PQ policy from day one, unsupported homes refused before any effect |
| Experiments retarget a user's installed Go service | D6 |
| A Rust write breaks rollback to Go | D7, T1 round trips in every phase |
| Windows: AF_UNIX server, DACL, `LockFileEx`, ready handle inheritance | Native Windows runs (C-2); `socket2` and `windows-sys` as the host already uses |
| Extraction conflicts with mobile lanes | Facade until X-1; X-1 preconditions and freeze |
| CONTRACT.md drift | Go is the oracle; the drift list goes to a Pen docs PR |
| `Cargo.lock` conflicts between lanes | Dependencies declared in P1-0, P2-0, P3-0 |
| Relay auth, entitlement and multitenancy bugs (security) | P3-C is C4: independent review, every negative case in G3 |
| Node identity derived with the phone seed rule | Only `from_seeds` with `identity.json` values; T1 checks node ids |
| Timing-heavy tests flake | AGENTS.md fake-child rule; 50 loaded runs for new deadline tests on an idle lane machine |
| The web client in `packages/pen-protocol` drifts | Same vectors in its tests; out of scope here |

## Phase 1 dispatch briefs

Every lane: base `goat2` after P1-0 lands; read AGENTS.md, `docs/lanes/PART1.md` and this entry; run as a `$loop` with its
own devlog; class C4 for P1-A, P1-B and P1-C (protocol, persisted state, host behaviour), C3 for P1-D and P1-E; local
review before the PR (at most two rounds, only P0/P1 block); labels `ci:rust-test` and `ci:rust-full`, plus `ci:pen` when it adds Go files under
`pen/conformance-vectors/host/`, plus native Windows proofs for P1-B and P1-C (C-2); done means merged with its gate's commands and
outputs in the PR body and `NOT RUN:` lines for anything skipped.

- **P1-0 scaffold**: Create the crates, layers, dependencies, module lists, owner-doc module files, the `goat2-pen-proto`
  facade, the Go `host` vector package with its one flag, and the CI crate mapping described above. Forbidden: any other
  logic. Done when the P1-0 gate commands pass and the PR is merged.
- **P1-A proto**: The P1-A row. Never edit `goat2-mobile-transport`; reach its modules only through `crate::` facade paths.
- **P1-B store + mesh**: The P1-B row. Byte-exact Go JSON shape is the bar (D7).
- **P1-C CLI + switch + harness**: The P1-C row and the switch contract. The default path must stay byte-for-byte unchanged,
  and a Rust-selected host must never send a Go daemon anything but the checking `status` request.
- **P1-D net**: The P1-D row. Every timer and limit carries its Go `path:line` in a constants table test.
- **P1-E discovery**: The P1-E row. No OS resolver changes (MagicDNS only talks to Quad100).

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `182788445c`: CHANGES REQUESTED, 2 P0 and 5 P1, all accepted and
fixed in this entry:

- P0: the switch did not isolate the control socket. Fixed by the `connect` check, the supervisor states and D5.
- P0: the MVP could skip persisted security state. Fixed by D7a and the G2 negative cases.
- P1: mismatch handling and rollback were underspecified. Fixed by the supervisor states, a default-path rule and the
  rollback steps (all reworked in round 2).
- P1: X-1 could not keep the API literally, and a `pathrace` re-export could not survive the flip. Fixed in D3 and X-1:
  `src/pen/` is kept, `pathrace` leaves the facade, and the `SessionPayload` change becomes its own PR with the mobile owner.
- P1: P1-0 did not provide the APIs that B and D need. P1-0 now ships the facade, the feature-tree checks, the one Go flag
  and the rule for dependency exceptions.
- P1: the permission gate contradicted Go. P1-B now tests repair, failure and refusal of the other channel's home.
- P1: the mobile and Windows gates could not prove the claims. Fixed by coordinator items C-1 and C-2.

P2 and P3 were fixed forward in the same pass: the op matrix, the allowed `impl` difference in T3, pinned write and dial-slot
limits, diagnostics fed from `crates/goat2-host`, `relay` verb ownership, the Dev variable prefix and confirmation of
shared-file ownership before P1-0.

Round 2, same reviewer, on `be0571b6ec`: CHANGES REQUESTED, 2 P0 and 4 P1. All were accepted and fixed:

- P0: Unix `pen_dial` bypassed `connect` and fell back to `pipe`. It is now routed through the check, with failures
  instead of fallback, and has tests for the three dial ops.
- P0: the separate status connection left a replacement race. The check now runs on the request's own connection
  (`continue`), and a replacement test covers it.
- P1: D7a covered only startup. It now also covers join, adopt, sync and disk merges, and sign-out while running.
- P1: rollback depended on version comparison and Go's `down`. The default path now has a version-independent
  `impl.yield` branch and a `yield` verb that writes no marker.
- P1: the supervisor rules conflicted. They are now one precedence table, with the service loop gated when the Rust binary
  is missing.
- P1: G2 needed phone admission before P2-H. Simulator pairing moved to G2b.

P2 items were fixed forward: the bound-invite guard in P2-B and the C-2 workflow exception.

Round 3, same reviewer, on `c7ca6216e2`: 0 P0, 3 P1, all accepted and fixed:

- P1: on the default path the service loop could register with a Rust leftover before or after a failed yield. Rust now
  marks the snapshot, registered and ready replies the loop and dial already read, so detection needs no new request.
- P1: a large `status` could exceed the 64 KiB probe cap. Rust puts `impl` first and answers `continue` compactly, and the
  probe identifies a Rust prefix on overflow.
- P1: a refused transition left direct admission running on a stale view. D7a now has a fail-closed state.

The P2 item was fixed forward: P1-C owns the Windows task lookup.

Round 4, same reviewer, on `51ede889df`: 0 P0, 2 P1, both accepted and fixed:

- P1: the snapshot marker was discarded by the parser, which P1-C did not own. The parser now keeps it, P1-C owns it, and a
  marked snapshot ends the service session before it is published.
- P1: registration and dial replies arrive after their effects. The Rust daemon now refuses side effects from unverified
  clients before running them (`impl_unverified`).

The P2 item was fixed forward: the Rust-path probe reuses the compact status.

Round 5, same reviewer, on `c81388c4a7`: 0 P0, 1 P1. Adding a field to `Snapshot` would break two exhaustive initializers
outside P1-C. Fixed: the marker is checked on the raw frame in `run_watch`, and `Snapshot` stays unchanged.

Round 6, same reviewer, on `57c0abf013`: APPROVE, 0 P0 and 0 P1. Rounds 3 to 6 go past the two-round default in AGENTS.md
because every round up to 5 still found P0 or P1 problems, and this blueprint had to finish with none.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/1e61fade` | Phase 0 blueprint thread | this devlog entry only | see PR (2026-12-18) |

## Verification Proofs

On `e7fea6aa2c`:

- `cd pen && go list -f '{{.ImportPath}}: {{join .Imports " "}}' ./...` -> the DAG above.
- `find pen/internal/<pkg> -name '*.go' ! -name '*_test.go' | xargs cat | wc -l` per package -> the inventory; total 68,387.
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 67 crates, 0 without a layer, 0 layer violations`.
- `rg -n 'pen_binary\(' crates` -> the four consumers listed above.
- `git log --since=2026-12-01 --name-only -- crates/goat2-mobile-transport/src/pen` -> the churn counts above.

NOT RUN: any build or test (this entry changes no code); Windows and macOS checks; live interop or load runs.

## Open Gaps

1. P1-0 scaffold: next step, unblocks every Phase 1 lane.
2. L2-E and L3-A/D scopes are assumed, not read from a devlog; the coordinator confirms them before X-1.
3. CONTRACT.md drift list: Pen owner docs PR.
4. ACME dependency choice and review: P3-D.
5. The Settings surface for the Labs choice (4a) needs a design pass against `DESIGN.md`.
6. Coordinator item C-1 (Phase 2b): a Rust mode for `scripts/mobile-paired-e2e.ts`, outside the parallel lanes.
7. Coordinator item C-2 (Phase 1): a native Windows CI job for the `goat2-pen-*` crates and the host-switch tests. Done
   by the `Windows Pen tests` job ([C-2 entry](./2026-12-18-pen-host-rust-c2-windows-ci.md)).
