# Phase 4 Go `pen/` Retirement & Cutover Plan

## Goal

Define the exact engineering inventory, decoupling prerequisites, zero-downtime canary relay burn-in (strictly without overwriting live `clisu-oracle` before canary passes), desktop/host binary cutover, CI Go job retirement, and final `pen/` deletion criteria needed to retire the Go Pen codebase (`pen/`) in favor of the Rust Pen workspace crates.

This plan builds directly on [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 4: dogfood, default, removal") and reflects verified repository state as of `origin/goat2` (`f6d8e54323`, 2026-12-19) alongside open Phase 2b/Phase 3 PRs `#6406` (`origin/feat/p2-2b-wire-g2b` at `5a23bdf0d0`), `#6399` (`feat/p3-a-relay-core`), `#6385` (`feat/p3-c-relay-policy`), and `#6398` (`feat/p3-d-relay-serve`). Class C4 (security/secret persistence, production relay cutover, release binary swap, CI retirement, deletion of 141,906 LOC).

## Baseline & Audit Evidence

Measured on `origin/goat2` (`f6d8e54323`):

- **Remaining Go tree under `pen/`**: **489 `.go` files (141,906 LOC)** across 29 directories — **202 production `.go` files (62,779 LOC)** and **287 `*_test.go` files (79,127 LOC)**.
- **Completed Rust Pen workspace crates** (note: Pen cryptography lives inside `goat2-pen-proto/src/pen/{identity,noise,login}.rs` extracted in X-1 — there is no separate `goat2-pen-crypto` crate in the workspace):

| Rust Crate | Layer | Prod `.rs` Files (LOC) | Test `.rs` Files (LOC) | Total `.rs` (LOC) | Status on `origin/goat2` + Active PRs |
|---|---:|---:|---:|---:|---|
| `crates/goat2-pen-proto` | 1 | 54 (16,098) | 11 (6,327) | 65 (22,425) | Merged (X-1 crypto extraction, X-2 session payload, P1-A wire/mesh/tokens/control/login/PQ) |
| `crates/goat2-pen-store` | 2 | 15 (2,331) | 2 (1,046) | 17 (3,377) | Merged (P1-B); this PR closes P2-G Hand-off #8 (`zeroize` secret wiping on drop/overwrite/error) |
| `crates/goat2-pen-net` | 2 | 16 (8,106) | 5 (2,897) | 21 (11,003) | Merged (P1-D: Noise transport, stream, relay client/uplink, direct TCP, pathrace, traffic meter) |
| `crates/goat2-pen-discovery` | 2 | 17 (4,770) | 4 (1,284) | 21 (6,054) | Merged (P1-E: mDNS, MagicDNS Quad100, directaddrs) |
| `crates/goat2-pen-node` | 3 | 177 (53,970) | 56 (20,274) | 233 (74,244) | Merged P2-A..P2-I (`#6342` P2-G, `#6396`); `#6406` (`feat/p2-2b-wire-g2b`, `5a23bdf0d0`) wires accounts, clients, dashboard & Gate G2b |
| `crates/goat2-pen-relay` | 3 | 20 (2,299) | 3 (1,817) | 23 (4,116) | P3-0 + P3-B v2 tunnel (`#6365`) merged; open PRs: `#6399` (P3-A core/room/transport/budget), `#6385` (P3-C policy/accounting), `#6398` (P3-D serve/extensions) |
| `crates/goat2-pen-cli` | 4 | 37 (8,153) | 17 (6,178) | 54 (14,331) | Merged P1-C..P2-I verbs; `up` service install (D6), `relay serve` (`#6398`), `relay check` (P3-E) remaining |
| `crates/goat2-mobile-transport` | 2 | 34 (21,276) | 22 (13,654) | 56 (34,930) | Merged; Go Pen deleted from mobile in L3-B (`#6334`, `ab47b192da`) |
| **Total Rust Pen** | — | **370 (117,003)** | **120 (52,477)** | **490 (169,480)** | — |

## Complete Go `pen/` Package Inventory vs Rust Replacements

Every `.go` package under `pen/` on `origin/goat2` (`f6d8e54323`):

| Go Package (`pen/...`) | Prod Files (LOC) | Test Files (LOC) | Key Entry Points (`path:line`) | Rust Equivalent | Disposition |
|---|---:|---:|---|---|---|
| `pen` | 1 (98) | 0 (0) | `pen/main.go:19-26` (embeds service units), `:59-98` (`main` verb dispatch) | `crates/goat2-pen-cli/src/verbs/mod.rs:44-111` | Delete in 4c after `up` service unit embed moves to Rust |
| `pen/internal/wire` | 2 (212) | 1 (86) | `pen/internal/wire/wire.go:56-177` | `goat2-pen-proto/src/pen/wire.rs`, `goat2-pen-net/src/limits.rs` | Replaced; delete in 4c |
| `pen/internal/ident` | 2 (220) | 2 (85) | `pen/internal/ident/ident.go:51-66` | `goat2-pen-proto/src/pen/identity.rs`, `src/node_identity.rs` | Replaced; retire `hygiene` Go test (`ci.yml:978-987`) in 4c |
| `pen/internal/strictjson` | 1 (114) | 0 (0) | `pen/internal/strictjson/strictjson.go:1` | `goat2-pen-proto/src/strictjson.rs` | Replaced; delete in 4c |
| `pen/internal/relays` | 1 (74) | 1 (98) | `pen/internal/relays/release.txt`, `dev.txt` | `goat2-pen-proto/src/pen/wire.rs:665-666`, `goat2-host-mesh/src/phones.rs:372-373` | **Relocate `.txt` allowlists** before deleting `.go` in 4c |
| `pen/internal/state` | 9 (796) | 10 (850) | `pen/internal/state/state.go:232-301` | `goat2-pen-store/src/{dirs,atomic,lock,identity,config}.rs` | Replaced (incl. zeroize in this PR); delete in 4c |
| `pen/internal/mesh` | 14 (4,655) | 17 (6,585) | `pen/internal/mesh/store.go`, `invites.go:458-493`, `bound.go`, `account.go` | `goat2-pen-proto/src/mesh/`, `goat2-pen-store/src/{mesh_file,offers}.rs`, `goat2-pen-node/src/membership/` | Replaced (incl. `#6406` + this PR); delete in 4c |
| `pen/internal/session` | 4 (890) | 10 (2,176) | `pen/internal/session/session.go` | `goat2-pen-proto/src/pen/{noise,session}.rs`, `src/pq.rs` | Replaced (X-1/X-2); delete in 4c |
| `pen/internal/stream` | 1 (284) | 2 (386) | `pen/internal/stream/stream.go:1` | `goat2-pen-proto/src/pen/stream.rs`, `goat2-pen-net/src/stream/` | Replaced; delete in 4c |
| `pen/internal/relay` | 5 (2,830) | 15 (3,079) | `pen/internal/relay/{conn,uplink,socket,tunnel,direct}.go` | `goat2-pen-net/src/relay/` | Replaced; delete in 4c |
| `pen/internal/pathrace` | 1 (577) | 9 (1,035) | `pen/internal/pathrace/pathrace.go:1` | `goat2-pen-net/src/pathrace/` | Replaced; decouple `seam_contracts.rs:10` before 4c |
| `pen/internal/traffic` | 2 (230) | 3 (241) | `pen/internal/traffic/meter.go:1` | `goat2-pen-net/src/traffic/` | Replaced; delete in 4c |
| `pen/internal/directaddrs` | 1 (131) | 1 (86) | `pen/internal/directaddrs/directaddrs.go:1` | `goat2-pen-discovery/src/directaddrs/` | Replaced; delete in 4c |
| `pen/internal/magicdns` | 3 (634) | 2 (788) | `pen/internal/magicdns/dial.go:1` | `goat2-pen-discovery/src/magicdns/` | Replaced; delete in 4c |
| `pen/internal/mdns` | 2 (2,215) | 1 (1,538) | `pen/internal/mdns/wire.go:1` | `goat2-pen-discovery/src/mdns/` | Replaced; delete in 4c |
| `pen/internal/login` | 5 (1,950) | 10 (1,671) | `pen/internal/login/client.go:1` | `goat2-pen-proto/src/pen/login.rs`, `goat2-pen-node/src/account/client/` | Replaced (`#6342`, `#6406`); delete in 4c |
| `pen/internal/daemon` | 59 (23,104) | 105 (28,008) | `pen/internal/daemon/daemon.go`, `control.go`, `account.go`, `clients.go`, `dashboard/*` | `goat2-pen-node/src/{runtime,control,membership,links,sessions,services,discovery,account,clients,dashboard}/` | Replaced on merge of `#6406`; **relocate `dashboard/{index.html,app.js,style.css}`** before 4c |
| `pen/internal/cli` | 44 (7,039) | 51 (10,811) | `pen/internal/cli/{up,service,service_task,relaycmd,relaycheck}.go` | `crates/goat2-pen-cli/src/verbs/` | **3 Go-only gaps remain**: `up` OS service install/supervision (Phase 4a), `relay serve` (`#6398`), `relay check` (P3-E) |
| `pen/internal/relayserver` | 24 (11,942) | 30 (13,757) | `pen/internal/relayserver/{relayserver,tunnel,push_apns}.go` | `crates/goat2-pen-relay/src/{transport,budget,room,tunnel,policy,accounting,extensions,serve}/` | P3-B merged (`#6365`); P3-A (`#6399`), P3-C (`#6385`), P3-D (`#6398`) open; P3-E soak + canary required before 4c |
| `pen/internal/logintest` | 2 (1,454) | 0 (0) | `pen/internal/logintest/cmd/logintest/main.go` (+1 file, 37 LOC) | None yet (test-only mock OIDC/login issuer) | **Must port test-only mock issuer to Rust** (or keep isolated fixture) before deleting Go |
| `pen/internal/relaytest` | 3 (925) | 1 (304) | `pen/internal/relaytest/cmd/relaytest/main.go` (+1 file, 137 LOC) | `goat2-pen-relay` once P3-A/C/D land | Replace Go `relaytest` spawns in Rust tests with in-process `goat2-pen-relay` before 4c |
| `pen/internal/phoneoracle` | 10 (1,474) | 7 (742) | `pen/internal/phoneoracle/` | `goat2-mobile-transport` (phone side is already 100% Rust after L3-B `#6334`) | Replace Go `phoneoracle` interop tests with `goat2-mobile-transport` directly before 4c |
| `pen/internal/interoptest` | 1 (55) | 0 (0) | `pen/internal/interoptest/` | Test-only Go interop helper | Retire with Go oracle tests in 4c |
| `pen/internal/netsim` | 1 (453) | 1 (368) | `pen/internal/netsim/` | Test-only Go network simulator | Retire with Go tests in 4c |
| `pen/conformance-vectors` | 0 (0) | 2 (1,145) | `pen/conformance-vectors/*.json` | Cross-language JSON vectors (`01`..`06`) | Keep JSON vectors; delete `.go` generator tests in 4c |
| `pen/conformance-vectors/host` | 1 (16) | 6 (5,288) | `pen/conformance-vectors/host/cmd/initiator/main.go` (+1 file, 233 LOC), `testdata/state/*` | `goat2-pen-proto/tests/*`, `goat2-pen-store/tests/*` | Freeze JSON vectors & `testdata/state/*`; retire Go `TestStateHelper` and `cmd/initiator` in 4c |
| **Total `pen/`** | **202 (62,779)** | **287 (79,127)** | **489 `.go` files (141,906 LOC)** | **490 `.rs` files (169,480 LOC)** | — |

## Remaining Go-Only Functionality & Decoupling Map

Before `pen/` can be retired, five concrete categories of Go-only functionality and cross-tree dependencies must be closed:

### 1. Remaining CLI Subcommands & Modes

All 20 top-level Go verbs (`pen/main.go:74-79`) have Rust verb files under `crates/goat2-pen-cli/src/verbs/`, plus Rust-only `yield` (`yield_cmd.rs`). Three subcommand behaviors remain Go-only on `origin/goat2`:

1. **`up` OS service installation, detached spawn, and Windows supervision** (`pen/internal/cli/service.go`, `service_task.go`, `up.go`, `pen/main.go:19-26` embedding `pen/install/{pen.service,si.goat.pen.plist,pen-task.xml}`):
   - Currently refused with exit 2 in `crates/goat2-pen-cli/src/verbs/up.rs:50-65` (`NO_SERVICE`, blueprint D6).
   - Required in **Phase 4a** (gated behind the opt-in implementation selection so dogfood never silently rewrites an existing Go OS service).
2. **`relay serve`** (`pen/internal/cli/relaycmd.go:186-759,826-932`, `relaycmd_security.go`, `relaypush.go`, `relaycmd_sighup_unix.go`):
   - Stubbed with exit 2 in `crates/goat2-pen-cli/src/verbs/relay/serve.rs:13-19` on `origin/goat2`.
   - Ported in open PR `#6398` (`feat/p3-d-relay-serve`, depends on `#6399` P3-A and `#6385` P3-C).
3. **`relay check`** (`pen/internal/cli/relaycheck.go`):
   - Stubbed with exit 2 in `crates/goat2-pen-cli/src/verbs/relay/check.rs:12-18` on `origin/goat2`.
   - Owned by pending lane **P3-E** (alongside `crates/goat2-pen-cli/tests/relay_load*` soak/load harness).

### 2. Compile-Time `include_str!` & Fixture Paths Inside `pen/`

Deleting `pen/` without relocating these files breaks `cargo build` and `cargo test`:

| Rust Consumer (`path:line`) | Current `pen/` Dependency | Phase 4c Action |
|---|---|---|
| `crates/goat2-pen-node/src/dashboard/assets.rs:12-16` | `pen/internal/daemon/dashboard/{index.html,app.js,style.css}` | `git mv` into `crates/goat2-pen-node/src/dashboard/assets/` |
| `crates/goat2-pen-proto/src/pen/wire.rs:665-666` & `crates/goat2-host-mesh/src/phones.rs:372-373` | `pen/internal/relays/{release.txt,dev.txt}` | `git mv` into `crates/goat2-pen-proto/src/pen/relays/` (single source of truth; `goat2-host-mesh` reads via `goat2_pen_proto::wire::compiled_relays`) |
| `crates/goat2-host/tests/seam_contracts.rs:10` | `include_str!("../../../pen/internal/pathrace/pathrace.go")` + Go execution at `:85` | Replace Go source scrape with Rust `goat2-pen-net::pathrace` contract test |
| `crates/goat2-pen-proto/tests/*`, `crates/goat2-host/tests/fleet_auto_hub/pen.rs:232`, `crates/goat2-pen-store/tests/state_d7a.rs:31` | `pen/protocol/vectors/*.json`, `pen/conformance-vectors/**/*.json`, `pen/conformance-vectors/host/testdata/state/*` | **Keep `pen/protocol/`** (`CONTRACT.md` + frozen JSON vectors) and freeze `pen/conformance-vectors/*.json` + `testdata/state/*` as language-neutral specs (per Phase 0 §4c) |

### 3. Test-Only Go Issuer, Relay, and Oracle Spawns (`Command::new("go")`)

Twenty-four Rust test files currently invoke `Command::new("go")` to build/run Go binaries from `pen/`:

- **Go login issuer (`pen/internal/logintest/cmd/logintest`)**: spawned by `crates/goat2-pen-node/tests/p2g_*.rs`, `crates/goat2-pen-cli/src/verbs/login_tests.rs:51`, `crates/goat2-pen-cli/tests/p2g_login_diff.rs:38`, `crates/goat2-mobile-transport/tests/svc_l2a_support/mod.rs:99`, `crates/goat2-client-ffi/tests/pen_go_support/mod.rs:44`, `crates/goat2-host/tests/seam_contracts.rs:85`.
  - **Pre-deletion requirement**: Port a lightweight Rust test-only mock login/entitlement HTTP server crate (or test support module in `goat2-pen-proto` / `goat2-pen-node` dev-deps) that implements the exact `logintest` HTTP contract (`start`, `wait`, `register`, `entitlement`, `refresh`, `vouch`, `forget`, `delete`, JWKS).
- **Go relay (`pen/internal/relaytest/cmd/relaytest` and `pen/.`)**: spawned by `crates/goat2-pen-net`, `crates/goat2-pen-node/tests/p2{b,c,d,f,g,h,i}_*`, `crates/goat2-pen-cli/tests/{t3_control,g2_support}`, `crates/goat2-pen-relay/tests/p3b_go_parity.rs:46`, `crates/goat2-mobile-transport/tests/{pen_rust_to_go_interop,svc_l2b_relay_interop}.rs`, `crates/goat2-client-ffi/tests/pen_transport_ffi.rs:45`.
  - **Pre-deletion requirement**: Once `goat2-pen-relay` (P3-A..D) is merged and Gate G3 passes, switch non-parity tests to in-process `goat2-pen-relay` and retire Go-vs-Rust parity suites in Phase 4c after freezing wire transcripts.
- **Go phone oracle (`pen/internal/phoneoracle`) & state/initiator helpers (`pen/conformance-vectors/host`)**: spawned by `crates/goat2-pen-store/tests/state_go_interop.rs:59-75`, `crates/goat2-pen-proto/tests/proto_go_initiator.rs:46`, `crates/goat2-pen-discovery/tests/discovery_live.rs:36`, `crates/goat2-pen-cli/tests/g2_support/mod.rs:34`.
  - **Pre-deletion requirement**: Replace `phoneoracle` with `goat2-mobile-transport` directly; freeze Go state fixtures into `testdata/state/*` and retire live Go-process tests in Phase 4c.

### 4. Desktop, Host, and Standalone Binary Cutover

- **Release workflows**:
  - `.github/workflows/goat2-release.yml:597-611` (macOS arm64) and `:1041-1128` (Linux) currently run `actions/setup-go` + `scripts/release/build-pen.sh` -> `GOAT2_PEN_BIN`.
  - `.github/workflows/goat2-windows-release.yml:489-563` (Windows) does the same.
  - **Phase 4a**: Add parallel `GOAT2_PEN_RUST_BIN` built from `cargo build --release --locked -p goat2-pen-cli --bin goat2-pen-rust` (preserving `GOAT2_PEN_BIN` untouched), shipping `goat2-pen-rust` beside `goat2-pen` with identical codesigning, notarization, arch/mode/version checks, and standalone `install-rust.{sh,ps1}` scripts.
  - **Phase 4b**: Flip default so Rust bytes ship as `goat2-pen` and Go bytes ship as `goat2-pen-go` for one full release cycle (`GOAT_PEN_IMPL=go` selects `goat2-pen-go`).
- **Host runtime switch**:
  - Already wired via `GOAT_PEN_IMPL` (`crates/goat2-mesh/src/pen/impl_select.rs:19`, `crates/goat2-host-mesh/src/pen_links/transport.rs:11-41`, `crates/goat2-host/src/pen_supervisor/`, `crates/goat2-host/src/pen_service.rs:65,168,526,597`, `crates/goat2-host-diagnostics/src/host_diagnostics.rs:40`).
  - Phase 4a adds the Settings > System > Machines Labs toggle (with `GOAT_PEN_IMPL` env override winning) and Coordinator item C-1 (`scripts/mobile-paired-e2e.ts:477-493` Rust mode staging `goat2-dev-pen-rust`).

### 5. CI Go Jobs & Crate Selector Retirement

Every Go touchpoint in `.github/workflows/ci.yml` to retire in Phase 4c (after Phase 4b burn-in completes and `Command::new("go")` tests are migrated):

| Workflow / Script | Lines | Current Role | Retirement Phase |
|---|---|---|---|
| `.github/workflows/ci.yml` (`pen` job) | `L562-610` | `setup-go` + `gofmt` + `go test -count=1 ./...` on `pen/` | Delete job in **4c** |
| `.github/workflows/ci.yml` (`pr-pen` job) | `L1761-1803` | Opt-in PR `gofmt` + `go test -count=1 ./...` | Delete job in **4c** |
| `.github/workflows/ci.yml` (`hygiene` job) | `L962-988` | `setup-go` + `go test -count=1 ./internal/ident/` | Delete Go step in **4c** (Rust `goat2-contracts` golden fixtures remain at `L1379`) |
| `.github/workflows/ci.yml` (`rust-tests`, `windows-pen-tests`, `pr-rust-test`, `rust-crates`) | `L202-204`, `L425-427`, `L1554-1556`, `L1853-1855` | `actions/setup-go` for Rust tests that spawn Go oracles/issuers | Remove `setup-go` steps in **4c** once Go test helpers are retired |
| `.github/workflows/goat2-release.yml` & `goat2-windows-release.yml` | `L600-611`, `L1043-1128`; `L491-563` | `setup-go` + `scripts/release/build-pen.sh` | Dual-ship in **4a/4b**; remove `setup-go` & `goat2-pen-go` in **4c** |
| `scripts/ci-select-rust-crates.py` & `.test.py` | `L68-133`; `L239-332` | Maps changed `pen/**/*.go` files to affected Rust crates | Simplify to Rust-only crate graph + frozen `pen/protocol/` vectors in **4c** |

## Zero-Downtime Canary Relay Burn-in Plan (Preserving Live `clisu-oracle`)

> **Hard Safety Invariant**: Live production relay `clisu-oracle` (`/opt/goat2-pen-relay/goat2-pen`, `/etc/goat2-pen-relay.env`, `goat2-pen-relay.service`, `/var/lib/goat2-pen-relay/{acme,meter.json}` — see `pen/install/goat2-pen-relay.service:1-58`) **MUST NOT be overwritten, restarted with Rust, or pointed at a Rust binary** until every pre-canary gate and the full 14-day canary burn-in pass with zero P0/P1 regressions.

### Pre-Canary Prerequisites (All Mandatory Before Provisioning Canary)

1. Merge P3-A (`#6399`), P3-C (`#6385`, C4 security review on entitlement JWT/JWKS, revocation, owner lineage, WS tickets, multitenancy), P3-D (`#6398`, C4 new-dependency review on ACME client), and P3-E (`relay check` + `relay_load*`).
2. Merge `#6406` (`P2-2b-wire`, Gate G2b) and this PR (`goat2-pen-store` `zeroize`, closing P2-G Hand-off #8).
3. Pass **Gate G3** locally and in CI:
   - All 27 `pen/internal/relayserver/relayserver_test.go` URL/wire cases + `quota_tunnel_scale_internal_test.go:229,275,366` green against `goat2-pen-relay`.
   - Go daemon fleet (40 peers via `relaytest.Fleet`) + mixed Go/Rust G2 suite + Rust mobile transport tests green through Rust relay.
   - Load/soak benchmark (1,200 concurrent sessions over 1,000 rooms):
     - Rust throughput **>= 95%** of Go baseline.
     - Added p99 latency **<= 110%** of Go baseline.
     - Peak RSS **<= 100%** of Go baseline.
     - Identical close-code histograms under scripted faults; all room/session/queue/FD counters return to **0** after graceful drain (`SIGTERM`).

### Stage 0 — Isolated Canary Provisioning (Zero Production Impact)

1. Provision a **separate canary origin** (e.g., `canary-relay.<domain>`, dedicated host or isolated IP/port — **never** listed in `pen/internal/relays/release.txt` or `dev.txt`, and **never** sharing `clisu-oracle`'s binary path, ACME cache, or meter state file).
2. Install an isolated systemd unit (`goat2-pen-relay-canary.service`) running `/opt/goat2-pen-relay-canary/goat2-pen-rust relay serve` with:
   - Dedicated state dir `/var/lib/goat2-pen-relay-canary/{acme,meter.json}` and env file `/etc/goat2-pen-relay-canary.env`.
   - Identical flag set to `pen/install/goat2-pen-relay.service:27` (`--enable-v2-tunnel --max-sockets 4096 --max-per-ip 512 --max-queued-mib 512 --max-queued-per-source-mib 16`, quotas, `--admin-listen` on loopback, `--entitlement-keys-file`, `--metered-cap-mib`, `--traffic-nodes`).
3. Verify externally with both Go and Rust `relay check --min-cert-days 14 https://canary-relay.<domain>` and loopback admin `/metrics` + `/healthz`.

### Stage 1 — 14-Day Dogfood Canary Burn-in

1. Opt-in dogfood machines (owner + lane machines running mixed Go and Rust `goat2-pen`, plus iOS/Android mobile clients) add the canary relay alongside `clisu-oracle` via `goat2-pen relay add https://canary-relay.<domain>`.
   - Because `clisu-oracle` remains untouched as the primary relay, any canary fault fails over transparently via existing multi-relay uplink failover (`goat2-pen-net` / `pen/internal/relay`).
2. Monitor continuously for **14 consecutive days**:
   - **Accounting parity**: compare canary traffic JSONL and meter totals against a paired Go relay carrying the same dogfood nodes — variance must stay within **<= 0.5%**.
   - **Stability**: zero panics, zero OOM kills, zero unbounded RSS growth (flat steady-state memory curve over 14 days), zero FD leaks, zero stuck sessions/rooms after `SIGHUP` JWKS reload and planned graceful drain tests.
   - **Protocol/Push**: APNs/FCM wake pushes, account rooms, v2 tunnel SID remapping, entitlement refresh/revocation, and close codes match Go behavior with zero user-visible regressions.
3. **Abort / Rollback Trigger (Stage 1)**: Any panic, security/auth bypass, accounting drift > 0.5%, sustained p99 > 110% of Go, or RSS leak immediately removes the canary via `goat2-pen relay rm`, stops `goat2-pen-relay-canary.service`, fixes the root cause, and resets the 14-day clock. `clisu-oracle` is never affected.

### Stage 2 — Zero-Downtime Cutover of Live `clisu-oracle` (Only After Stage 1 Passes)

1. Stage versioned binaries side by side on `clisu-oracle`:
   - Keep existing Go binary intact at `/opt/goat2-pen-relay/goat2-pen-go-<ver>`.
   - Stage verified Rust binary at `/opt/goat2-pen-relay/goat2-pen-rust-<ver>`.
   - Backup `/var/lib/goat2-pen-relay/meter.json` and verify Rust loads the Go-written `meter.json` cleanly (dry-run validation).
2. Perform blue/green or socket-drain cutover:
   - Point `/opt/goat2-pen-relay/goat2-pen` symlink atomically (`ln -sfn ... && mv -Tf ...`) to `goat2-pen-rust-<ver>` and execute graceful drain + restart (`systemctl reload-or-restart goat2-pen-relay.service`, during which multi-relay clients fail over to secondary relays with zero session loss, or use a secondary standby relay to drain traffic first).
   - Run `relay check` immediately post-cutover and verify `/healthz`, TLS cert, active uplink re-registration, room/v2 tunnel traffic, and meter continuity.
3. **Instant Rollback Runbook (< 30 seconds)**:
   - Repoint `/opt/goat2-pen-relay/goat2-pen` symlink back to `/opt/goat2-pen-relay/goat2-pen-go-<ver>` and restart `goat2-pen-relay.service`. Because `meter.json` and ACME cache schemas are byte-compatible (D7), Go resumes immediately without data loss.

## Phase 4 Cutover Schedule & Final `pen/` Deletion Criteria

### Phase 4a — Opt-in Packaging & OS Service Parity
- Implement Rust `up` OS service installation/supervision (`pen.service`, `si.goat.pen.plist`, `pen-task.xml`) gated behind `GOAT_PEN_IMPL=rust` / Labs setting (preserving D6 safety for Go users).
- Ship `goat2-pen-rust` beside `goat2-pen` via `GOAT2_PEN_RUST_BIN` in `.github/workflows/goat2-release.yml` and `goat2-windows-release.yml` + standalone `install-rust.{sh,ps1}`.
- Complete Coordinator item C-1 (`scripts/mobile-paired-e2e.ts` Rust mode) and Settings > System > Machines Labs toggle.
- Dogfood ring rollout: owner machines -> lane machines -> broader opt-in fleet across macOS, Linux, and Windows.

### Phase 4b — Default Flip (Rust Becomes `goat2-pen`)
**Entry Criteria (all must hold simultaneously):**
1. **4 consecutive weeks** of Phase 4a dogfood on macOS, Linux, and Windows with zero open P0/P1 issues.
2. T0–T5 conformance/interop suites green on every `goat2` merge for **14 consecutive days**.
3. Zero `pen_supervisor` crash latches across dogfood fleet; Go-Rust-Go state round trips verified on macOS, Linux, and Windows; `installcheck.sh` and `installcheck.ps1` passing with Rust binary.
4. Relay canary **Stage 1 (14-day burn-in)** passed and live `clisu-oracle` Stage 2 cutover healthy.
5. Mobile L3 complete (L3-B `#6334` already merged; L3-C `phoneoracle` migration complete).

**Mechanism**: Release workflows package the Rust binary as `goat2-pen` and the Go binary as `goat2-pen-go` for one release cycle, with `GOAT_PEN_IMPL=go` selecting `goat2-pen-go` for instant client rollback.

### Phase 4c — Final `pen/` Go Deletion
**Deletion Criteria (every item required before opening the deletion PR):**
1. **Two consecutive releases** shipped on the Rust default with zero `GOAT_PEN_IMPL=go` rollback usage and explicit owner sign-off.
2. Live relay fleet (`clisu-oracle` and all release/dev relays) running `goat2-pen-relay` for >= 2 releases with zero rollback.
3. All compile-time `include_str!` assets moved out of `pen/internal/` (`dashboard/*` -> `crates/goat2-pen-node/src/dashboard/assets/`; `relays/{release,dev}.txt` -> `crates/goat2-pen-proto/src/pen/relays/`).
4. All 24 Rust test files migrated off `Command::new("go")` (`logintest` replaced by Rust test mock issuer; `relaytest` replaced by in-process `goat2-pen-relay`; `phoneoracle` replaced by `goat2-mobile-transport`; `seam_contracts.rs` decoupled from `pen/internal/pathrace/pathrace.go`).
5. Final wire/control conformance vectors frozen in `pen/protocol/` (`CONTRACT.md` + `pen/protocol/vectors/*.json`) and `pen/conformance-vectors/*.json` + `testdata/state/*`.

**What gets deleted in Phase 4c**:
- All 202 production `.go` files (62,779 LOC) and 287 `*_test.go` files (79,127 LOC) under `pen/` (`pen/main.go`, `pen/internal/**`, Go test harnesses under `pen/conformance-vectors/**`).
- `pen/go.mod`, `pen/go.sum`, `pen/scripts/{build,devbuild,devsrc}.sh`, `scripts/release/build-pen.sh` (Go cross-build), and `goat2-pen-go` fallback packaging.
- CI Go jobs (`pen`, `pr-pen`) and all `actions/setup-go` steps in `.github/workflows/{ci,goat2-release,goat2-windows-release}.yml`; simplify `scripts/ci-select-rust-crates.py`.

**What stays permanently**:
- `pen/protocol/CONTRACT.md` and `pen/protocol/vectors/*.json` (language-neutral protocol spec and golden vectors shared with `packages/pen-protocol` web client and Rust suites).
- Frozen JSON vectors and state fixtures in `pen/conformance-vectors/` (or moved under `pen/protocol/vectors/` in the same PR with updated test paths).

## Open Gaps

1. **P3-A (`#6399`), P3-C (`#6385`), P3-D (`#6398`) merge & P3-E implementation**: required to unblock Gate G3 and Stage 0 canary provisioning.
2. **`#6406` (`P2-2b-wire`) merge**: wires accounts, clients, and dashboard in `goat2-pen-node`/`goat2-pen-cli` and lifts D7a.
3. **Rust test-only mock login issuer**: needed before `pen/internal/logintest` and `setup-go` in Rust CI jobs can be removed in Phase 4c.
4. **Rust `up` OS service installer (Phase 4a)** and **Settings > System > Machines Labs toggle** (pending `DESIGN.md` pass).
5. **Coordinator item C-1**: Rust mode in `scripts/mobile-paired-e2e.ts`.
