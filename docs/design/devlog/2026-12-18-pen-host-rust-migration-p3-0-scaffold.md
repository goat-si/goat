# Pen host Rust migration, P3-0: scaffold for lanes P3-A to P3-E

## Goal

Land the one shared PR that the Phase 3 lanes build on, as "Phase 3: the relay server" in
[the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) describes, in the way
[P2-0](./2026-12-18-pen-host-rust-migration-p2-0-scaffold.md) set up the node. It adds the `goat2-pen-relay` crate
(layer 3) with one folder per lane, every already-locked dependency lanes P3-A to P3-D need, the contracts the lanes
share, and the `relay serve` and `relay check` verb files in `goat2-pen-cli`. It adds no relay behaviour. Once it
merges, P3-A to P3-E branch from `goat2` and work in disjoint files.

Class: C3 (shared manifests, lockfile, layer rules, the CI selector and new shared types; no protocol or runtime
behaviour). Go stays the oracle; `pen/**` is untouched (D4).

## Baseline & Audit Evidence

Baseline: `goat2` at `aaf8b74f35` (#6322, P2-2a-wire, over #6324, P2-H), 2026-12-18.

- Observed: `pen/internal/relayserver` has 24 non-test Go files (11,942 lines). `go list` shows it imports, from Pen,
  only `ident`, `strictjson` and `wire`, all ported in `goat2-pen-proto`; so the relay depends on the protocol crate
  alone among the Pen crates (blueprint graph: `proto --> relay`). Outside the standard library it imports only
  `github.com/coder/websocket`, which maps to `tokio-tungstenite` over hyper upgrades.
- Observed: the standard-library needs that map to crates are `crypto/ed25519` (entitlements, Ed25519 JWTs, the
  account-room challenge), `crypto/hmac` and `crypto/sha256` (HS256 JWTs, push dedupe), `crypto/ecdsa` and
  `crypto/rsa` with `encoding/pem` and `crypto/x509` (APNs ES256 and FCM RS256 provider keys), `crypto/subtle`,
  `crypto/tls`, `encoding/hex`, `net/http` (server, and the push and OAuth clients), `net/netip` (trusted proxy
  prefixes) and `time` (RFC3339 stamps, UTC months and days). All map to crates already in `Cargo.lock`: `ring`
  covers ES256 and RS256, `rustls-pki-types` reads PEM, `ipnet` holds prefixes.
- Observed: two Phase 3 needs are not in `Cargo.lock`: ACME (`golang.org/x/crypto/acme/autocert` in
  `pen/internal/cli/relaycmd.go`; candidate `instant-acme`, as the blueprint says) and an HTTP/2 client for APNs
  (`push_apns.go` speaks the APNs HTTP/2 provider API; hyper's `http2` feature brings `h2`, not locked today).
- Observed: the relay's commands live in the CLI package: `relay serve` in `pen/internal/cli/relaycmd.go` (from
  `serveConfig` and `parseServe` to `runRelayServe` and `loopbackHost`, lines 186-759, then `parseTrafficNodes`
  and `parseEntitlementKeys`, lines 826-932), `relaycmd_security.go`, `relaypush.go`, `relaycmd_sighup_unix.go` and
  `relaycmd_sighup_other.go`; `relay check` in `relaycheck.go`, a client-side probe (`/healthz`, certificate days
  left, 64 KiB each way through a check node and a client) over `relay`, `state` and `ident`. Lines 37-185 and
  761-825 of `relaycmd.go` (`RunRelay` to `runRelayLs`, `runRelayDownload`, `downloadOrigin`, `dnsName`) stay
  with P2-C; its `relay/mod.rs` doc now cites those ranges (it cited 37-187 and 762-830, which overlapped serve).
- Observed: `crates/goat2-pen-cli/src/verbs/relay/mod.rs` (P2-C) answered `relay serve` and `relay check` with
  `pen: relay is not supported by goat2-pen-rust yet` (exit 2), before its own dispatch.

## Decisions

- **Crate and layer** (blueprint "Target architecture"): `goat2-pen-relay`, layer 3, in `[workspace.dependencies]`;
  membership comes from the `crates/*` glob, its layer from `[package.metadata.goat2]`, so `scripts/check-layers.py`
  needs no edit. It depends on `goat2-pen-proto` only among workspace crates, never on `goat2-host*` (D10) or
  `quinn`. The relay starts no child process, so it needs no `goat2-engine-api`.
- **Third-party dependencies**, all already locked: `base64`, `bytes`, `chrono`, `ed25519-dalek` (as
  `goat2-pen-proto` declares it), `futures-util`, `hex`, `hmac`, `sha2`, `http-body-util`, `hyper` (client,
  server, http1), `hyper-util` (tokio), `ipnet`, `rand`, `ring`, `rustls` and `tokio-rustls` with `tls12`,
  `rustls-pki-types`, `serde`, `serde_json`, `socket2`, `subtle`, `thiserror`, `tokio`, `tokio-tungstenite`
  (workspace version, no TLS feature: TLS is `tokio-rustls`), `tracing`, `url`, `webpki-roots` 0.26 and `zeroize`.
  No `instant-acme` and no `h2`: P3-D brings both with its C4 new-dependency review.
- **Relay folders.** Each folder's `mod.rs` holds its lane's doc (scope, Go sources) and, where Go has settings, its
  section of the relay's settings with Go's defaults and "0 means the default" rules, tested. The lane adds its files
  there and declares them in that `mod.rs`. Every non-test Go relay file has exactly one accountable owner:

  | Folder | Lane | Go sources (`pen/internal/relayserver/` unless named) |
  |---|---|---|
  | `transport/` | P3-A | `relayserver.go` (`ServeHTTP` and the upgrade path, `hostMatches`, `requestOrigin`, `sourceKey`, `clientSourceKey`, `authenticate`, the socket loops, `Close`), `listen.go`; `noiseSessionKind` (`mempressure.go:61-63`, used at `relayserver.go:1946`) |
  | `budget/` | P3-A | `outq.go`; the `queued`, `reading` and `shares` accounting of `relayserver.go` |
  | `room/` | P3-A | the room and session parts of `relayserver.go` (rooms, SIDs, pending and active limits, eviction, ACKs, fair share) |
  | `tunnel/` | P3-B | `tunnel.go`; the tunnel branches of `relayserver.go`, and `offerTunnelFrame` / `offerTunnelFrameWith` (`outq.go:284-298`) on P3-A's queue |
  | `policy/` | P3-C | `entitlement.go`, `authrefresh.go`, `revocation.go`, `ownerslot.go`, `ws_ticket.go`; the trusted-proxy rules of `relayserver.go` |
  | `accounting/` | P3-C | `meter.go`, `meterstate.go`, `quota.go`, `observe.go`, `traffic.go` |
  | `serve/` | P3-D | `mempressure.go` (except `noiseSessionKind`), `mempressure_linux.go`, `mempressure_other.go`; the library half of `pen/internal/cli/relaycmd.go` (`serve`, `serveOn`, `prepareCache`, `autocertManager`, `meterKeeper`, `removeStaleTemps`, `writeFileAtomic`, and `parseEntitlementKeys`, which start-up and the key store's reload share, `relaycmd_security.go:126,149`), `relaycmd_security.go` (the entitlement key store), `relaypush.go`, `relaycmd_sighup_*.go` |
  | `extensions/` | P3-D | `accountroom.go`, `push.go`, `push_http.go`, `push_provider.go`, `push_jwt.go`, `push_apns.go`, `push_fcm.go` |

  `relayserver.go` is one file with three lanes' code in it; P3-A owns it, and P3-B and P3-C port only the named
  parts. The Go code shares one lock set across rooms, meters, quotas and tunnels, so P3-B and P3-C build their parts
  as components the core calls (state machines, buckets, verifiers, stores) and P3-A wires them in, as P2-2a wired the
  node lanes.
- **Shared contracts** (crate root; P3-0 wrote them, then the P3-A integrator owns them with `lib.rs` and the
  manifest, and another lane changes them only through the coordinator):
  - `contract.rs`: the contract sizes, close codes, `VERSION` and the `/healthz` body, and `Limits` with
    `Limits::resolved` (Go's `New`). Values the wire already defines (`MESSAGE_MAX`, challenge and answer lengths,
    1003 and 1009) come from `goat2-pen-proto`.
  - `route.rs`: `route::public` and `route::admin`, Go's `ServeHTTP` and `AdminHandler` tables in Go's order, on
    the decoded path (Go's `URL.Path`). The Host check, `DisablePublicAdmin`, the tunnel switch and node id checks
    stay with the handlers.
  - `config.rs`: `Config`, every setting Go keeps on `Server`, as one section per lane (`TransportConfig`,
    `RoomConfig`, `BudgetConfig`, `TunnelConfig`, `PolicyConfig`, `AccountingConfig`, `ServeConfig`), each in
    its lane's folder. Admin and stream tokens are a `Token` whose `Debug` never shows the value. Handles Go also
    keeps on `Server` (entitlement and JWT verifiers, the push service, the traffic log writer, quota `AccountOf`,
    the revocation-store-full callback) are passed to the core's constructor by the lane that owns their type.
  - `hooks.rs`: `Role` (`node`, `client`, `tunnel`; a tunnel's logical streams are `client`, as in
    `tunnel.go:188,222-224`), `ReadKind` and the `Hooks` trait (Go's public `Hooks`, default no-ops = Go's nil
    hooks). Go's unexported test hooks stay inside their lane.
  - `clock.rs`: `Clock` and `SystemClock`, the wall clock behind TTLs, leases, entitlement times and the meter;
    timers use tokio's clock.
  - `service.rs`: `RelayService` (`serve`, `serve_admin`, `close`: Go's `ServeHTTP`, `AdminHandler`,
    `Close` with its two bounded waits), which the core implements and `serve` (and P3-E's harness) runs, with the
    response `Body` type and `Peer` (remote address, and whether the listener terminated TLS, which
    `requestOrigin` needs without a public origin); and `MemoryPressure`, the cgroup check P3-D implements and the
    core asks before each upgrade.
  - `error.rs`: `Error` (`Config` with Go's message as written, `Io`) for start-up and serving. Lane errors with
    Go's messages (`ErrEntitlement*`, `ErrOwnerSlot*`, `ErrRevocation*`) belong to P3-C.
- **CLI verb files.** `verbs/relay/serve.rs` (P3-D) and `verbs/relay/check.rs` (P3-E) answer
  `pen: relay serve is not supported by goat2-pen-rust yet` and `pen: relay check is not supported by goat2-pen-rust
  yet` (exit 2, nothing on stdout, the home never opened) until their lanes land. The verb named now includes the
  subverb (before: `pen: relay is not supported ...`), as `ls --until-revoked` already does. P2-C's `relay/mod.rs`
  changed only to declare the two files and dispatch them from `dispatch`; `add`, `rm`, `ls`, `download`, the
  usage line and the unknown-subverb answer are unchanged. No `account`, `login` or `logout` file (P2-G) changed.
- **`relay check` belongs to P3-E**: it is a client of a relay (through `goat2-pen-net` and `goat2-pen-store`,
  never `goat2-pen-relay`), the same probe P3-E's harness and Gate G3's canary run against Go and Rust relays, and it
  keeps P3-D (TLS, ACME, admin, drain, account rooms, push) from growing further. So that `Cargo.lock` changes once,
  `goat2-pen-cli` also declares what the check needs, all locked: `hyper` (client, http1), `hyper-util`,
  `http-body-util`, `rustls` and `tokio-rustls` with `tls12` (with `goat2_pen_net::ws::default_tls`), and
  `x509-parser` for the certificate's `notAfter`.
- **CI mapping** (`scripts/ci-select-rust-crates.py`): `pen/internal/relayserver/` adds `goat2-pen-relay` and
  keeps every crate it selected before; so do the five `pen/internal/cli` files whose library half the relay ports
  (`relaycmd.go`, `relaycmd_security.go`, `relaypush.go`, `relaycmd_sighup_unix.go`, `relaycmd_sighup_other.go`),
  while `relaycheck.go` keeps the CLI mapping. `PR_TEST_COMPANIONS` pairs the relay with `goat2-pen-cli`, whose
  harness serves it. The crate lands in the `core` test shard (`scripts/ci-rust-tests.sh` `family()`, no edit), and the
  hand-run `Windows Pen tests` job (`.github/workflows/ci.yml` `WINDOWS_PEN_CRATES`) lists it with the other
  `goat2-pen-*` crates.

## Lane ownership

| Lane | Owns (only these files change) | Scope | Starts |
|---|---|---|---|
| P3-A | `crates/goat2-pen-relay/src/{transport,budget,room}/**`; after P3-0 the crate root (`lib.rs`, `contract.rs`, `route.rs`, `config.rs`, `hooks.rs`, `clock.rs`, `service.rs`, `error.rs`) and `crates/goat2-pen-relay/Cargo.toml` | hyper upgrade and tokio-tungstenite with explicit message limits; `/healthz`, `/v1/node`, `/v1/client`; challenge; rooms, SIDs, pending and active limits, eviction, ACKs, fairness and queue budgets, idle and write timers; `RelayService`; wiring B and C in | now |
| P3-B | `crates/goat2-pen-relay/src/tunnel/**` | `/v2/tunnel`: SID remapping, OPEN buckets (128 burst, 64/s; rejected 16, 1/s), per-stream refusal, teardown | now (components); wired by P3-A |
| P3-C | `crates/goat2-pen-relay/src/{policy,accounting}/**` | entitlement JWT, renewal, revocation, owner lineage, WS tickets, multitenancy; quotas, meter and its state file, observe, traffic JSONL | now (components); wired by P3-A |
| P3-D | `crates/goat2-pen-relay/src/{serve,extensions}/**`, `crates/goat2-pen-cli/src/verbs/relay/serve.rs` | TLS (static, ACME, plain on loopback), admin listener, drain, cgroup memory pressure; account rooms and push providers; the `relay serve` flags | now; `instant-acme` and `h2` only after the coordinator's C4 dependency review |
| P3-E | `crates/goat2-pen-cli/tests/relay_load*`, `crates/goat2-pen-cli/src/verbs/relay/check.rs` | load and soak harness; `relay check` | now against the Go relay; the Rust relay once P3-A and P3-D serve it |

Nobody else edits these files. `crates/goat2-pen-cli/Cargo.toml`, `verbs/mod.rs` and `lib.rs` stay with the P2-A
integrator and `verbs/relay/mod.rs` with P2-C; `Cargo.lock` and the root `Cargo.toml` change again only through a
coordinator-approved dependency exception.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/1ade6438` | P3-0 scaffold thread | this entry, `goat2-pen-relay`, the relay verb files, root manifest and lock, the CI selector | see PR (2026-12-18) |

## Verification Proofs

On the P3-0 branch, base `aaf8b74f35` (the PR carries the exact head):

- `cargo test --locked -p goat2-pen-relay -p goat2-pen-cli` -> exit 0: `goat2-pen-relay` lib 17 passed (contract
  sizes and `Limits`, both route tables, role and read-kind names, every settings section's defaults, quota bursts,
  token redaction); `goat2-pen-cli` lib 32 (P2-C's relay verb tests and the new `relay serve` / `relay check`
  refusals, which open no home), `tests/checked_client.rs` 2, `control.rs` 3, `g2_clientops.rs` 4, `g2_d7a.rs` 4,
  `g2_daemon.rs` 11, `g2_mesh.rs` 3, `g2_paths.rs` 3, `g2_services.rs` 9, `oracle.rs` 1 (Go oracle built from this
  checkout), `t3_control.rs` 3; 0 failed, 0 ignored.
- `cargo clippy --locked -p goat2-pen-relay -p goat2-pen-cli --all-targets -- -D warnings` -> exit 0, no warnings.
  `cargo fmt --all --check` -> exit 0.
- The binaries, with an empty scratch `HOME`: `goat2-pen-rust relay serve --plain` and `goat2-dev-pen-rust relay
  serve --plain` -> `pen: relay serve is not supported by goat2-pen-rust yet`, exit 2; `relay check
  https://x.test` -> the check line, exit 2; `relay` -> `usage: goat2-pen relay serve|add|rm|ls|download|check`,
  exit 2; `relay bogus` -> `goat2-pen relay: unknown command "bogus"`, exit 2; the scratch home stayed empty.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked |
  python3 scripts/check-layers.py` -> `check-layers: ok, 74 crates, 0 without a layer, 0 layer violations` (both).
- `cargo tree --locked -p <crate> -e normal,build,dev` and `--target <t> -e features` for
  `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu` -> 0 lines naming `goat2-host` or
  `quinn`, for `goat2-pen-relay` and `goat2-pen-cli`; the relay's only workspace dependency is `goat2-pen-proto`.
- `git diff aaf8b74f35 -- Cargo.lock` -> 43 added lines, none removed: the `goat2-pen-relay` package and seven
  lines in `goat2-pen-cli` (`goat2-pen-relay`, `http-body-util`, `hyper`, `hyper-util`, `rustls`,
  `tokio-rustls`, `x509-parser`); no new third-party package. The lock was updated offline.
- `python3.13 scripts/ci-select-rust-crates.test.py` (the machine's `python3` 3.9 has no `tomllib`) -> 38 tests OK.
  Against the base selector the new cases fail (4 failures: relayserver `relayserver.go` and `push_apns.go`, the
  relay companion plan `cargo test --locked --no-fail-fast -p goat2-pen-cli -p goat2-pen-relay`, the relayserver
  core shard); the `relaycmd*` and `relaypush.go` mappings added after review fail 4 more against the first
  commit's selector.
- `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 133 / 134 (largest new or changed `.rs` file:
  `policy/mod.rs`, 238 lines). `node scripts/check-discipline.ts` -> `discipline: 0 finding(s)`.
  `git diff --check` -> clean.

NOT RUN: a native Windows or Linux build (macOS only here; the target-specific feature graphs resolve). NOT RUN:
`ci:rust-test`, `ci:rust-full` and the hand-run `Windows Pen tests` job (labels and dispatch are the coordinator's
call; this PR carries none). NOT RUN: G3 (no relay behaviour yet).

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `bce50eefad`: APPROVE, 0 P0 and 0 P1. Its seven P2 and P3
items are fixed here:

- `Role::Client` documents that a tunnel's logical streams are clients (`tunnel.go:188,222-224,254`).
- `RelayService` takes a `Peer` with `tls`, which `requestOrigin` (`relayserver.go:939-952`) needs, and
  `close` documents Go's two bounded waits (`relayserver.go:1257-1265`, `traffic.go:454-499`).
- `check.rs` no longer imports a test helper from `serve.rs`: each verb file keeps its own, so P3-D and P3-E share
  no file.
- `parseEntitlementKeys` belongs to the relay library (`serve/`), because start-up and the key store's reload both
  call it.
- Exact ranges: P2-C `relaycmd.go:37-185,761-825` (its `relay/mod.rs` doc corrected), P3-D `186-759,826-932`;
  `offerTunnelFrame` (`outq.go:284-298`) is P3-B's on P3-A's queue; `noiseSessionKind` (`mempressure.go:61-63`)
  is P3-A's.
- The CI selector maps the five `pen/internal/cli` files whose library half the relay ports to `goat2-pen-relay`.
- `Quota::effective_bursts` ports `effectiveBurst` (`quota.go:153-158`); the `serve` doc states the `--plain` rule
  (loopback only without a public origin, `relaycmd.go:400-405`).

The reviewer also confirmed no dropped CI selection over 679 Pen paths, that the lock adds only the relay and CLI
lines, and clean dependency trees on macOS, Linux and Windows.

## Open Gaps

1. ACME (`instant-acme`, TLS-ALPN-01) and APNs over HTTP/2 (`h2` through hyper's `http2` feature) are new crates.
   P3-D asks the coordinator for the C4 new-dependency review and regenerates the lock in its own PR, after merging
   `goat2` (as after P1-0 and P2-0). Any other new dependency is the same exception.
2. Integration order: P3-A defines the core and `RelayService`; P3-B and P3-C land components with their own tests;
   P3-A (or a later wiring PR) connects them, as P2-2a did for the node. G3's URL-only cases
   (`relayserver_test.go:239,293,320,691`) need P3-A and P3-D's `relay serve` first.
3. `relay serve` and `relay check` name their subverb in the unsupported answer now. No host code or test parses that
   text (checked with `grep` over `crates/`, `apps/` and `scripts/`).
