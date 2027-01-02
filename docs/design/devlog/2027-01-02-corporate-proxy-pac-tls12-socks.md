# Corporate Proxy & TLS Hardening (PAC/WPAD Latch-Off, TLS 1.2+ Floor, H2->H1 Fallback, SOCKS4/5)

Date: 2027-01-02
Branch: `feat/corporate-proxy-pac-tls12-socks`
Work Class: C3 (shared networking, TLS, proxy, and outbound HTTP/MCP transport hardening; UI: No)

## Research Gate (`RESEARCH-GATE-01`)

### Open Questions
1. Where should OS PAC/WPAD auto-proxy + persistent latch-off, SOCKS4/4a/5/5h tunneling, TLS 1.2+ enforcement + structured failure classification + rate-limited logging, and persistent per-endpoint H2->H1 fallback live under the workspace layer rules (`scripts/check-layers.py`), `goat2-pen-net` D10 (no `goat2-host*` deps), `goat2-host-core/src` +0 net, and zero new external crates?
2. What SSRF/DNS-pinning, FFI/cross-compile (`cargo-xwin`), credential-redaction, SOCKS DNS-leak, and ratchet landmines constrain the implementation?

### Lanes
- **Architecture Research Lane** (`324e429d-b8d9-4e30-9ee7-c05738541a64`): Mapped outbound HTTP/WS/MCP/Pen builders across layers L0–L6, checked `Cargo.lock` (`reqwest 0.12.28` has `rustls-tls` + `h2` without `socks`; `windows-sys 0.61.2`, `rustls 0.23.49`, `tokio-rustls 0.26`, `rcgen 0.14.12` already locked), and compared Option A (layer-scoped `goat2-pen-net` L2 + `goat2-host-kit` L1) vs Option B (new L0 crate).
- **Risk & Counter-Evidence Lane** (`c154bac3-5b6b-4bb0-bcf7-cc455aac5b65`): Identified SSRF-pinned `.no_proxy()` boundaries (`oauth/net_guard.rs`, `pinned_fetch.rs`, `cloud/net.rs`, `declarative/net.rs`, `outbound_webhooks/dispatcher.rs`, `dial_direct`), `windows-readonly-sync` / `unlocked-spawns-and-pipes` / `rust-production-unwrap-expect` ratchets, `cargo-xwin` Windows cross-check, `CFRunLoopRunInMode` bounded timeouts + `CFRelease`, `socks5` vs `socks5h` / `socks4` vs `socks4a` DNS locality, and proxy userinfo redaction.

### Sources
- `crates/goat2-pen-net/Cargo.toml:12-38` (2027-01-02): Layer 2, D10 forbids `goat2-host*`, pins `rustls 0.23` (`ring`, `tls12`) and `tokio-rustls 0.26`.
- `crates/goat2-pen-net/src/ws.rs:102-220` (2027-01-02): `default_tls` and `dial_ws` direct TCP + `tokio_rustls` + `tokio_tungstenite`.
- `crates/goat2-host-kit/Cargo.toml:14-64`, `src/power.rs:270-360`, `src/durable_fs.rs:1-130` (2027-01-02): Layer 1 shared host kit, macOS `#[link(name = ..., kind = "framework")]` + RAII `CFRelease`, durable atomic file writes.
- `crates/goat2-host-mcp/src/oauth/net_guard.rs:310-340`, `src/remote_mcp_tunnel.rs:135-145`, `src/remote_mcp_tunnel/ws_loop.rs:180-195` (2027-01-02): MCP OAuth SSRF-pinned client and Remote MCP outbound HTTP/WS clients.
- `Cargo.lock:4056,6029,6133,8641` (2027-01-02): `h2`, `rcgen 0.14.12`, `reqwest 0.12.28`, `windows-sys 0.61.2` (`Win32_Networking_WinHttp` available without lockfile churn).
- Apple CoreFoundation/CFNetwork docs (2027-01-02): `CFNetworkExecuteProxyAutoConfigurationURL`, `CFStreamClientContext`, `CFRunLoopRunInMode`, `CFRunLoopSourceInvalidate`, `kCFProxyTypeKey`.

### Alternatives Compared
1. **Option A (Chosen) — Layer-Scoped Owning Modules (`goat2-pen-net` L2 + `goat2-host-kit` L1)**:
   - `crates/goat2-pen-net/src/{tls.rs,proxy/{mod,socks,pac,pac_macos,pac_windows}.rs}` owns Pen's explicit TLS 1.2+ config + handshake failure classifier + `SharedClock` rate-limited logger, pure-Rust SOCKS4/4a/5/5h + HTTP/HTTPS CONNECT tunnel dialer, and OS PAC/WPAD evaluation (macOS SystemConfiguration/CFNetwork, Windows WinHTTP) with bounded failure counter and persistent on-disk latch-off. Wired into `ws::dial_ws` (relay dials only; `dial_direct` stays strictly proxy-free).
   - `crates/goat2-host-kit/src/outbound/{mod,tls,h2_fallback}.rs` owns the `reqwest` outbound TLS 1.2+ floor (`min_tls_version(Version::TLS_1_2)`), structured error-chain handshake classifier + per-key rate-limited logger, and persistent per-endpoint H2->H1 fallback store (`durable_fs::write_file_atomic`) + execution helper.
   - Wired into `crates/goat2-host-mcp/src/{oauth/net_guard.rs,oauth/fetch.rs,oauth/gateway/upstream.rs,remote_mcp_tunnel.rs,remote_mcp_tunnel/ws_loop.rs}`, `crates/goat2-host-kit/src/pinned_fetch.rs`, `crates/goat2-host-cloud/src/cloud/net.rs`, `crates/goat2-host-forge/src/forge/native/http/client.rs`, `crates/goat2-host-connectors/src/declarative/net.rs`, and `crates/goat2-host-gateway/src/gateway/outbound_webhooks/dispatcher.rs`.
   - Cost: Zero new workspace crates, zero new external crates/versions (`Cargo.lock` gains only 7 workspace member dependency edges to already-locked crates), zero layer violations, zero `goat2-host-core/src` edits.
2. **Option B (Rejected) — New Layer 0 Transport Crate (`crates/goat2-net-proxy`)**:
   - Single shared crate below L1/L2, but introduces a new workspace crate outside owned-files scope and triggers root `Cargo.toml`/`Cargo.lock` CI escalation.

### Decisions Changed by Research
- Kept `.no_proxy()` strictly intact on all SSRF-pinned clients (`NetGuard`, `pinned_fetch`, `CloudHttp`, `declarative/net`, `outbound_webhooks/dispatcher`, and Pen `dial_direct`) so proxy routing never bypasses DNS pinning.
- Used `#[link(name = ..., kind = "framework")]` + RAII `CFRelease` on macOS (matching `goat2-host-kit/src/power.rs`) and `windows-sys` `Win32_Networking_WinHttp` on Windows with RAII `GlobalFree`/`WinHttpCloseHandle`, avoiding child process spawns and lockfile churn.
- Used pure-Rust async SOCKS4/4a/5/5h client dialer (avoiding adding `tokio-socks` to `Cargo.lock` and supporting SOCKS4/4a which `reqwest` omits), strictly separating local DNS (`socks4`/`socks5`) from proxy-side DNS (`socks4a`/`socks5h`).

## Pre-Build Audit (Phase A)
- Write scope: `crates/goat2-pen-net/` (excluding `src/direct/session.rs`), `crates/goat2-host-kit/src/{lib.rs,pinned_fetch.rs,outbound/}`, `crates/goat2-host-mcp/src/{oauth/net_guard.rs,oauth/fetch.rs,oauth/gateway/upstream.rs,remote_mcp_tunnel.rs,remote_mcp_tunnel/ws_loop.rs}`, `crates/goat2-host-cloud/src/cloud/net.rs`, `crates/goat2-host-forge/src/forge/native/http/client.rs`, `crates/goat2-host-connectors/src/declarative/net.rs`, `crates/goat2-host-gateway/src/gateway/outbound_webhooks/dispatcher.rs`.
- Ratchet guards: `goat2-host-core/src` untouched (+0 net); all new/edited files < 1000 lines; zero production `.unwrap()`/`.expect(`; zero non-Unix `File::open(dir)?.sync_all()`; zero child process spawns; proxy credentials stripped from all logs and error texts.

## C-Gate Review Log
- **Round 1** (`codex` / `gpt-6.3-astra`, `thr_fb8d558aeb709b5d67936e787a8154e8`, `CHANGES_REQUESTED`):
  - Fixed P1-1: Wired `shared_system_proxy()` (env + OS PAC with `default_pac_latch_path()`) into `NetEnv::system()` by default, bypassing loopback targets unless an explicit proxy is configured.
  - Fixed P1-2: Backed `shared_h2_fallback_store()` with `default_h2_fallback_path()`, added per-request H1 reselection + error observation to `ForgeHttpClient` and `RemoteMcpController` (with `<data_dir>/h2_fallback.json`).
  - Fixed P1-3: Disabled `fAutoLogonIfChallenged` (`0`) in `pac_windows.rs` so untrusted WPAD responders cannot elicit domain credentials.
  - Fixed P1-4: Started H2 and TLS error classification at `reqwest::Error::source()` (skipping URL-bearing outer Display) and normalized persisted H2 fallback reasons to fixed low-cardinality labels.
  - Fixed P2/P3 findings: Bounded concurrent blocking PAC evaluations (`Semaphore(2)`), fixed macOS non-PAC proxy array loop, fell back to static proxy/DIRECT on `ERROR_WINHTTP_AUTODETECTION_FAILED` without explicit PAC URL, serialized `H2FallbackStore` disk writes under `io_lock`, scoped `ws_loop.rs` TLS failure logging to `wss://` `Tls`/`Io` errors, fixed `ProxyEndpoint::parse` default/explicit port 80 handling, validated SOCKS5 reply `RSV == 0` and non-empty RFC 1929 auth fields, tightened HTTP `CONNECT` status-line check, and removed third-party tool name from `socks.rs`.
- **Round 2** (`codex` / `gpt-6.3-astra`, `thr_fb8d558aeb709b5d67936e787a8154e8`, `CHANGES_REQUESTED`):
  - Fixed P1-1: `PacResolver::resolve_async` awaits semaphore capacity within the deadline instead of `try_acquire_owned()`, separating contention from PAC failures; added `healthy_concurrent_burst_waits_for_capacity_without_latching_off`.
  - Fixed P1-2: `H2FallbackStore` persists via `durable_fs::write_file_atomic_create_dirs` so missing nested XDG/LOCALAPPDATA/HOME parent directories are created automatically; updated restart test to use a nested missing parent directory.
  - Fixed P2-1/P2-2: `ForgeHttpClient` builds `client`/`unpooled` H2-capable with `hardened_client_builder()` so TTL expiry/clear can recover H2; `ws_loop.rs` only logs TLS handshake failures on `TungsteniteError::Tls` or classified `Io` TLS errors.
- **Round 3** (`codex` / `gpt-6.3-astra`, `thr_fb8d558aeb709b5d67936e787a8154e8`, `CHANGES_REQUESTED`):
  - Fixed P1: Tracked hung timed-out PAC workers with a race-free 3-state `AtomicU8` + `hung_workers` counter so saturation caused by already-timed-out workers counts toward the default threshold (3) while healthy contention stays uncounted; extended blocked evaluator test to production default threshold 3 with RAII drop release before assertions.
  - Fixed P2: Wired explicit `Connector::Rustls(goat2_pen_net::tls::default_tls())` into `remote_mcp_tunnel/ws_loop.rs`.

## Verification Log
- `cargo test --locked -p goat2-pen-net`: PASS (60 lib + 72 integration = 132 passed, 0 failed; includes PAC persistent latch-off across restart/reset/timeout, healthy concurrent burst without latching, PAC & WinHTTP parser + credential redaction, TLS <1.2 refusal + classification, closed-before-handshake + untrusted cert classification, per-key rate-limited logger, SOCKS4/4a/5/5h tunneling, HTTP CONNECT with Basic auth + post-header byte preservation).
- `cargo test --locked -p goat2-host-kit --lib outbound`: PASS (3 passed, 0 failed; proves `reqwest` TLS 1.2+ floor refuses TLS 1.1 as `protocol_version`, real ALPN `h2` `GOAWAY(PROTOCOL_ERROR)` latches to HTTP/1.1 persistently across restart with zero H2 retries on restart, and per-key TLS log rate limiter).
- `cargo test --locked -p goat2-host-kit --lib pinned_fetch`: PASS (4 passed, 0 failed).
- `cargo test --locked -p goat2-host-mcp --lib oauth::net_guard`: PASS (5 passed, 0 failed; includes `client_for_enforces_tls_1_2_floor_and_refuses_tls_1_1`).
- `cargo test --locked -p goat2-host-cloud --lib cloud::net`: PASS (4 passed, 0 failed).
- `cargo test --locked -p goat2-host-connectors --lib declarative::net`: PASS (3 passed, 0 failed).
- `cargo test --locked -p goat2-host-gateway --lib outbound_webhooks`: PASS (58 passed, 0 failed).
- `cargo test --locked -p goat2-host-forge --lib forge::native::http`: PASS (21 passed, 0 failed).
- `cargo clippy --locked --all-targets -p goat2-pen-net -p goat2-host-kit -p goat2-host-mcp -p goat2-host-cloud -p goat2-host-connectors -p goat2-host-gateway -p goat2-host-forge -- -D warnings`: PASS (0 warnings, 0 errors).
- `pnpm check:ratchets` + `python3 scripts/check-layers.py --manifests`: PASS (`80 crates, 0 without a layer, 0 layer violations`).
- `NOT RUN:` Native macOS (`SystemConfiguration`/`CFNetwork`) and Windows (`WinHttpGetProxyForUrl`) runtime execution on this Linux build host; Windows compilation is verified by Stage 1 CI `cargo-xwin`, macOS by Stage 2 `pr-macos`.
