# Pen host Rust migration, P3-D: relay serve, extensions and the `relay serve` flags

## Goal

Lane P3-D of "Phase 3: the relay server" ([the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md),
[the P3-0 scaffold](./2026-12-18-pen-host-rust-migration-p3-0-scaffold.md)): port the serving half of the Go relay
and its two extensions into `goat2-pen-relay`'s `serve/` and `extensions/` folders, and the flags of
`goat2-pen-rust relay serve` into `goat2-pen-cli`'s `verbs/relay/serve.rs`, against the P3-0 contracts, so the
relay core (P3-A), tunnels (P3-B) and policy and accounting (P3-C) plug in without editing this lane's files.

Class: C4 (TLS and certificate issuance, entitlement key handling, push credentials and device ownership, and two
new third-party crates). Go stays the oracle; `pen/**` is untouched (D4).

## Baseline & Audit Evidence

Baseline: `goat2` at `95d70101` (#6354), which includes P3-0 (#6333) and the removal of the dead
`unsupported()` in `verbs/mod.rs` (#6357).

- Go sources ported, all read in full: `pen/internal/relayserver/mempressure*.go`, `accountroom.go`,
  `push.go`, `push_http.go`, `push_provider.go`, `push_jwt.go`, `push_apns.go`, `push_fcm.go`;
  `pen/internal/cli/relaycmd.go:186-759,826-932`, `relaycmd_security.go`, `relaypush.go`,
  `relaycmd_sighup_unix.go`, `relaycmd_sighup_other.go`; `golang.org/x/crypto/acme/autocert` (v0.58.0 in the
  module cache) for `--autocert`.
- Observed: `serveOn` needs the relay core it serves (`relayserver.New`, `Server.Listen`, the meter state
  methods, `ServeHTTP` and `AdminHandler`). P3-A has not landed, so serving goes through a seam (below) and is
  tested with a fake core.
- Observed: account rooms and the push handlers reach into `Server` internals that belong to P3-A (socket
  reservation, queue budgets) and P3-C (entitlement verification, revocation, metering, quotas). They are built as
  components behind ports, as P3-0 planned for P3-B and P3-C.

## Decisions

- **The seam with the core.** `serve::server::RelayFactory::build(RelayParts) -> BuiltRelay`. `RelayParts` carries
  the `Config` the flags filled (with `serve.disable_public_admin` set when an admin listener runs), the `Hooks`,
  the entitlement verifier settings (the hot-reloading `EntitlementKeyStore`, issuer, audience, room), the push
  service, the traffic log and the cgroup memory check. `BuiltRelay` gives back the `RelayService`, an
  `Admission` (`listen.go`'s caps, asked at accept before any byte is read; its guard holds the place until the
  connection ends) and, when metering, a `MeterState` (`RestoreMeter`, `TakeMeterChange`, `MarkMeterChanged`,
  `WriteMeter`).
- **`relay serve` until the core lands.** `verbs/relay/serve.rs` parses and checks every flag exactly as Go
  (`p3d_relay_serve_diff` compares 66 command lines with the Go binary: exit code, stdout and stderr byte for byte, except serde_json's own words after `invalid JSON: `), then asks
  `relay_core()`, which returns `None` until P3-A's wiring PR returns its factory there. With none, a valid
  command line answers `pen: relay serve is not supported by goat2-pen-rust yet` (exit 2) as before; a bad one
  fails as Go's does (exit 1, the flag package's usage where Go prints it). The verb never opens the home. That
  one-function change is the only edit the wiring needs in this lane's files.
- **Extension ports** (`extensions/mod.rs`): `Grant` (what an extension reads from a verified entitlement,
  Go's method names: account, node, expiry, `CanRelay`, scopes, jti, `CapBytes`, `EffectiveRateBytesPerSec`)
  and `EntitlementGate` (`s.Entitlements != nil`, `extractEntitlementToken`, `verifyEntitlementToken` with
  revocation applied inside, `multiTenantEntitlement`, `isRevokedAt`, `entitlementNow`, the skew,
  `clientSourceKey`, `requestOrigin`). Account rooms add `AccountRoomHost` (limits, socket reservation with its
  queue budget, meter and quota attachment). P3-C's `Entitlement` implements `Grant`; P3-A implements the rest.
- **Serving** (`serve/conn.rs`): hyper HTTP/1.1 with upgrades; Go's `ReadHeaderTimeout` (10 s), `ReadTimeout`
  (30 s) and the public listener's `WriteTimeout` (30 s) as read and write deadlines on the stream, cleared when
  the core answers 101 (Go's WebSocket accept clears them); TLS handshakes bounded at 10 s; headers capped at
  `MaxHeaderBytes` plus Go's 4 KiB slack; shutdown closes the core, saves the meter a last time, then gives both
  listeners 5 s to finish requests in flight (Go's `Shutdown` context).
- **TLS**: `--cert/--key` read as `tls.LoadX509KeyPair` (PKCS#8, SEC1, PKCS#1; Go's error texts), TLS 1.2 and
  up on ring. `--autocert` (`serve/acme/`) keeps autocert's `DirCache` layout (`<host>` = SEC1 key + chain,
  `acme_account+key`), so a Go relay's cache keeps working after the switch and back.
- **Push from the environment** (`serve/push_env.rs`): `relaypush.go` with its messages; the service is closed
  however serving ends.

### C4 new-dependency review

Two crates are new to `Cargo.lock`, both declared only in `crates/goat2-pen-relay/Cargo.toml`:

| Crate | Why | Configuration | Review |
|---|---|---|---|
| `h2` 0.4.21 | APNs speaks only HTTP/2 (`push_apns.go`) | hyper's `http2` feature (client) | The hyperium HTTP/2 implementation hyper itself uses; all its dependencies (`atomic-waker`, `fnv`, `indexmap`, `slab`, `tokio-util`, ...) were already locked. Used only by the APNs client; the relay's listeners stay HTTP/1.1. |
| `instant-acme` 0.8.6 | `--autocert` (Go: `golang.org/x/crypto/acme/autocert`) | `default-features = false, features = ["ring"]`: no `hyper-rustls`, no platform verifier, no aws-lc | Maintained by a rustls maintainer; the relay gives it its own `HttpClient` (hyper over tokio-rustls, webpki-roots, https only, 1 MiB bodies, 60 s per request), so its HTTP stack is ours. Its `ring` feature turns on `rcgen/pem`, which brings `pem` 4.0.1 (base64 and serde_core, both locked). |

`cargo tree --locked -p goat2-pen-relay -e normal,build` for `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`,
`x86_64-pc-windows-msvc` and `aarch64-linux-android` builds exactly three crates that were not built before:
`h2`, `instant-acme`, `pem` (plus the already-locked `rcgen`, now a relay dependency). `Cargo.lock` also
records `instant-acme`'s optional `hyper-rustls` platform-verifier subtree (`rustls-platform-verifier`,
`rustls-native-certs`, `jni*`, `simd_cesu8`, `webpki-root-certs`, a second `windows-link`); none of it is built
for any target with these features (the trees above), and the existing `windows-link` entries gained their version
suffix only because a second version is now listed. No other manifest changed.

## Lane ownership

Changed: `crates/goat2-pen-relay/src/{serve,extensions}/**`, `crates/goat2-pen-relay/tests/p3d_*`,
`crates/goat2-pen-cli/src/verbs/relay/serve.rs` and `serve/`, `crates/goat2-pen-cli/tests/p3d_relay_serve_diff.rs`,
this entry, and the dependency exception above (`crates/goat2-pen-relay/Cargo.toml`, `Cargo.lock`). No file of
P3-A, P3-B, P3-C, P3-E, P2-A or P2-C changed.

## Differences from Go (deliberate, each documented at its code)

- Serving: HTTP/1.1 only (Go also offers h2 over TLS; every relay route is HTTP/1.1); an idle keep-alive
  connection closes when its last request's read deadline passes (Go: 60 s idle); the read deadline counts from the
  end of the headers.
- `--autocert`: P-256 certificates only (ring cannot make RSA keys); the first certificate is fetched at start in
  the background instead of inside the first handshake (handshakes for the host are refused until it arrives);
  first-issue retries back off 1 min to 30 min; the challenge certificate is kept in memory only; a corrupt cache
  file is logged and replaced; Windows refuses `--autocert` (no declared crate can check or set the cache's ACL).
- Account rooms: strict Ed25519 verification (refuses low-order keys Go accepts); a refused join leaves no empty
  room; the queue budget is returned on every path; queued frames cost length + 128 bytes.
- Push: Go's outcome-and-error pair is `Ok(Delivered)`, `Ok(TokenGone)` or `Err(text)`; dropping a send cancels
  it; `HTTPS_PROXY` is not honoured; APNs refuses a gateway without HTTP/2; an absurd `ttlSec` is 400 instead of
  wrapping; start-up errors keep Go's prefixes with the OS's own reason text.
- Flags: Go's hexadecimal float syntax is refused by the float flags; a key file that is not valid JSON is refused
  as in Go, but the decoder's own words after `invalid JSON: ` are serde_json's.
- Durability, stricter than Go: on unix a failed folder sync after a state file's rename is an error (the meter
  keeper retries; the push store keeps its journal and retries compaction, and a `.seen` file whose folder sync
  failed is synced again before the next record, else 503). A push store holding more devices or tombstones than
  the configured limits loads whole (Go drops the excess and then compacts it away); the limits refuse only new
  devices. A notify reserves its delivery queue slots before it writes its dedupe records, so a full queue can no
  longer turn a retry into a duplicate. The entitlement key store keeps the digest of the very bytes its keys came
  from (Go hashes the file again).

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `0834a5af`: REQUEST CHANGES, 2 P0, 8 P1, 2 P2. All fixed,
each with a test that failed before the fix:

- P0 push store: lower limits at start erased registrations and tombstones; a failed folder sync after the
  snapshot rename could be followed by a journal truncation (both inherited from Go). Fixed as above.
- P1 the accept-time admission guard was dropped when a connection was upgraded: it now lives in the stream, so a
  WebSocket holds its place in the caps until it closes (`p3d_an_upgraded_socket_holds_its_place_in_the_caps`).
- P1 the public accept loop was detached at the drain deadline and its failures unobserved: it is supervised, a
  non-temporary accept error ends serving with Go's `accept tcp` text, and past the grace period every remaining
  connection is dropped (`p3d_shutdown_drops_what_is_still_open_after_the_grace_period`).
- P1 `Grant` lacked `IssuedAt`, `IsUnmetered`, `ControlRate`, `ControlBurst`: added; the account-room ports
  and the kick see every policy field (`p3d_the_grant_reaches_the_meter_quota_and_kick_whole`).
- P1 key digest and keys from different reads; a malformed `x` beside a good `pub`; four origin and float
  parsing differences (`https://bücher.example`, `https://example.org?`, `https://x%zz.test`, `+NaN`): fixed,
  and the differential test now runs 58 command lines against the Go binary.
- P1 notify queue capacity lost between plan and dedupe write: slots are reserved first.
- P1 three Clippy findings: fixed.
- P2 the push HTTP client's pool release could wait past the request deadline; the connection tests could pass on
  a timed-out read or a sleep: fixed.

Round 2, same reviewer, on `86a5d902`: REQUEST CHANGES, 1 P0, 1 P1, 1 P2; every round-1 regression case passed.

- P0 shutdown awaited the public accept loop twice when it had ended and the admin listener was still busy at the
  deadline (`JoinHandle polled after completion`): each is now awaited to its end at most once
  (`p3d_a_busy_admin_listener_past_the_grace_period_ends_serving_cleanly` panics on the round-2 code).
- P1 origins: Go 1.26's strict colons (`https://a:b:443`, `https://a:42:` refused) and RFC 6874 zones
  (`https://[fe80::1%25eth0]:8443` accepted, `[1.2.3.4]` and an empty zone refused) are ported from
  `net/url` `parseHost`; five more command lines in the differential test.
- P2 the admission test's read helper now fails on a timeout.

Round 3, same reviewer, on `8154b6f9`: 0 P0, 1 P1, 1 P2; the round-2 shutdown and colon/zone fixes confirmed.

- P1 a `[` after the start of an origin's host was accepted (`https://a[::1]:443`, `https://[[::1]`,
  `https://[::1][::2]`); Go 1.26.11 refuses it as an invalid IP-literal, and so does the port now (three more
  differential cases).
- P2 the server tests' read helper accepts only a reset as a read error, and the upgraded echo read is bounded.

Round 4, same reviewer, on `e2cfeeb7`: APPROVE, 0 P0, 0 P1, 0 P2, 1 P3 (the devlog called the differential test
byte for byte although it masks the JSON decoder's wording; reworded above).

## Verification Proofs

On the rebased branch (base `goat2` `a8a8b7db`, which includes P3-B #6365), Linux x86_64, Go 1.26.11 on `PATH`
for the oracles (the machine's default Go 1.22 cannot build `pen/`):

- `cargo test --locked -p goat2-pen-relay -p goat2-pen-cli` -> exit 0, 430 passed, 0 failed, 0 ignored:
  `goat2-pen-relay` lib 255, `p3d_account_room` 14, `p3d_account_room_http` 5, `p3d_acme` 11, `p3d_acme_http`
  5, `p3d_acme_issue` 5, `p3d_push_apns` 3, `p3d_push_fcm` 2, `p3d_push_http` 1, P3-B's `p3b_go_parity` 3 and
  `p3b_tunnel` 20; `goat2-pen-cli` lib 60, `p3d_relay_serve_diff` 1 (66 command lines against the Go
  binary), and the existing harness suites (`checked_client` 2, `control` 3, `g2_clientops` 4, `g2_d7a` 4,
  `g2_daemon` 11, `g2_mesh` 3, `g2_paths` 3, `g2_services` 9, `oracle` 1, `p2g_login_diff` 2, `t3_control` 3).
- `cargo clippy --locked -p goat2-pen-relay -p goat2-pen-cli --all-targets -- -D warnings` -> exit 0.
  `cargo fmt --all --check` -> exit 0. `git diff --check` -> clean. `node scripts/check-discipline.ts` ->
  `discipline: 0 finding(s)`.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked |
  python3 scripts/check-layers.py` -> `check-layers: ok, 74 crates, 0 without a layer, 0 layer violations`.
- `cargo tree --locked -p <crate> -e normal,build,dev --target <t>` for `x86_64-unknown-linux-gnu`,
  `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`: 0 lines naming `goat2-host` or `quinn` for both crates.
- Fail-first: `p3d_relay_serve_diff` against the P3-0 skeleton: FAILED, every case differed (Rust answered exit 2
  "not supported" where Go fails with exit 1). Push service lib suite against `todo!()` bodies: 54 new tests
  failed; push providers against the skeleton: 51 failed; account rooms against a 501 handler: 13 of 13 failed;
  ACME against an API skeleton: 0 of 11, 0 of 5 and 0 of 4 passed. `serve/conn.rs`: removing the deadlines fails
  `p3d_a_request_body_slower_than_the_read_timeout_is_cut_off`, and not clearing them on 101 fails
  `p3d_upgraded_sockets_outlive_the_read_and_write_timeouts`. Each review fix's regression test failed on the code
  before it (listed above).

NOT RUN: a native macOS or Windows build or test (only the Linux target is installed here; the Windows-only paths
of `serve/files.rs` and the push store are not compiled). NOT RUN: a real Let's Encrypt issuance, real APNs and FCM
sends, power-loss fault injection. NOT RUN: an end-to-end `relay serve` (needs P3-A's core). NOT RUN: CI
(`ci:rust-test`, `ci:rust-full`, the hand-run Windows Pen tests); the PR carries no labels.

## Open Gaps

1. P3-A's wiring: return the core's `RelayFactory` from `verbs/relay/serve.rs` `relay_core()`; implement
   `Admission`, `MeterState`, `EntitlementGate`, `AccountRoomHost`; route `/v1/account-room/*` to
   `serve_account_room` and `/v1/push/*` to `serve_push`; add `AccountRooms::kick` to `RevokeEntitlement`'s count
   and `AccountRooms::close` to `Close`; ask the `MemoryPressure` in `RelayParts` before each upgrade.
2. Duplicates to fold into P3-C's when it lands: `ValidAccountID` / `ValidRoomID` (`serve/flags.rs`, account
   rooms, push) and `ValidJTI` (push).
3. G3's URL-only cases and an end-to-end `relay serve` run need P3-A.
