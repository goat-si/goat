# 40 Dependencies

```mermaid
flowchart BT
  contracts["goat2-contracts"]
  store["goat2-thread-store"] --> contracts
  api["goat2-engine-api (trait + types, shared process utilities)"] --> contracts
  codex["goat2-engine-codex"] --> api
  host["goat2-host"] --> store
  host --> api
  host --> codex
  host --> contracts
  parity["goat2-parity"] --> contracts
  tsgen["packages/contracts-rs (generated)"] -.from.-> contracts
  web["apps/web"] --> tsgen
  desktop["apps/desktop"] -. "spawns (target: or attaches)" .-> host
```

- Planned (PART_HOT, 2026-12-03): `goat2-host` splits into layered `goat2-host-*` crates; target graph and layer rules in [41_host_crates.md](41_host_crates.md). This file keeps describing the real graph until each crate lands.
- Only `goat2-host` combines crates. Store and drivers never depend on each other or on the host.
- Engines plug in through `goat2-engine-api` (`EngineFactory` / `EngineSession` / `EngineEvent`, owned by lane E); every driver (Codex now, Claude/ACP in Part 2) implements it. It also holds the process utilities host crates share (`process.rs`, and `spawn_guard.rs`: the process-wide lock for child spawns and pipe/socketpair creation, goat2_spawn_cloexec).
- `apps/web` reaches the host only through `packages/contracts-rs` types over WebSocket; no Node
  server, no Electron IPC for thread data.
- `apps/desktop` knows the host only as a binary path + env (data dir, port, token), or (target) the `host.json` of a running host.
- Root `Cargo.toml`: no `[patch]`. Keep trees small; `libc` only under `cfg(unix)`.
- One shared build cache (kache) for every worktree.

- Part 2 (planned): `goat2-engine-sdk` -> `goat2-engine-api`, `goat2-contracts`; `goat2-host` -> `goat2-engine-sdk` (via the factory registry). Drivers never depend on `goat2-host`.
- Part 2 (planned): `goat2-engine-acp` -> `goat2-engine-api`, `goat2-contracts`; it spawns `goat2-acp-mcp-bridge` as a separate binary (found beside the running exe or `$GOAT2_ACP_MCP_BRIDGE`), not a crate dependency. `goat2-acp-mcp-bridge` depends on no goat2-* crate.
- `goat2-engine-codex` -> `url` 2 (WHATWG URL parsing with UTS46/IDNA, same as v1 `new URL`) for OpenAI-route classification; owner decision 2026-11-29 instead of a hand parser.
- `goat2-engine-codex` -> `goat2-secret-redaction` (lane P3-V's single ruleset): diagnostic text (failed-turn, exit, refusal and probe reasons, stderr for the diagnostics log) goes through `redact_diagnostic`; the driver's own `scrub.rs` is gone.
- `goat2-thread-store` -> `goat2-secret-redaction` (owner 2026-12-01): tool output kept in `blobs/` passes the shared ruleset before it is written. `goat2-secret-redaction` depends on no goat2 crate.
- `goat2-thread-store` -> `libc` (cfg unix) and `windows-sys` 0.61 (cfg windows; `Win32_Foundation`, `Win32_Storage_FileSystem`): identity of the open `goat.jsonl` handle (device and inode on unix; volume serial number and file id from `GetFileInformationByHandleEx(FileIdInfo)` on Windows) so the recovery check and a reopened append handle catch a log replaced outside the store (goat2_win_store_identity, 2026-12-05).


- `packages/agent-cursor` -> `packages/contracts-rs` (types only). `apps/web` and future phone/recording surfaces -> `packages/agent-cursor`. (P3-K, 2026-11-29)

- `packages/secret-redaction` (P3-V, owner 2026-11-29): the single secret-redaction ruleset as data (`rules.json`: sensitive form fields per v1 PreviewPrivateMode, secret names per v1 inPageFetch SECRET_NAME, token patterns Bearer/Basic, Authorization/Cookie headers, JWT, sk-/ghp_/xox* keys, Luhn-checked card numbers) + a thin TS engine; one shared fixture file both engines must pass. `apps/browser-helper`, `apps/desktop`, `apps/web` -> `packages/secret-redaction`; `crates/goat2-host` (`secrets::redact`) -> `packages/secret-redaction/rules.json` (data only, include_str). No other ruleset; `goat2-engine-codex` scrub moves onto it.
- `crates/goat2-host` -> `rusqlite` (same bundled SQLite as `goat2-thread-store`), `unicode-normalization`, `unicode-general-category` for the v1 search matcher (P5-S, 2026-11-29).
- `crates/goat2-host-cua` -> `unicode-general-category` (already in the workspace and Cargo.lock): the desktop key guard drops Unicode control and format characters from key and modifier names before it matches a system shortcut (2026-12-11).
- `crates/goat2-host` -> `ignore` 0.4 (gitignore matching), `notify` 8 (folder watching) (P3-F, PRD part3/files.md decision 2).
- `crates/goat2-fleet` -> `goat2-contracts`, `goat2-engine-api`, `libc` (cfg unix only), `windows-sys` 0.61 (cfg windows only: disk, memory and CPU counters of the machine probe); `crates/goat2-host` -> `goat2-fleet` (R-E, PART4 plan.md:64,72).
- `crates/goat2-mesh` -> `goat2-contracts`, `goat2-engine-api` (spawn_guard only); Pen 2 (`pen/`, Go) is reached over its control socket, no Go/Rust link (R-D).
- `crates/goat2-control` -> `goat2-contracts` only (none yet), `openraft` =0.10.1 (serde feature; PRD home.md stack), `serde`/`serde_json`/`thiserror`/`tokio`, `zstd` 0.13 (snapshot files, PRD home.md raft/snapshots/*.bin); dev: `turmoil` 0.7 (PRD part4/plan.md 4.5 tests), `tempfile` 3; `goat2-host` -> `goat2-control` (wires mesh as transport) (R-I).
- Forge providers run inside the Rust host; they do not require a Node helper.
- `apps/desktop` (dev only) -> `@electron/fuses` 2.1.3: build-time only, `scripts/build-dev-app.sh` flips the Electron fuses for GOAT 2 (Dev) (Node inspector off unless `GOAT2_DEV_INSPECT=1`); not shipped in the app (lane G).
- `crates/goat2-screen-cell` -> `rquickjs` 0.15 (default std only, bundled C; no dynamic loading, module loader or WASM), `serde`, `serde_json`; the host spawns it as a binary and never links rquickjs in-process (P3-S).
- `crates/goat2-host` -> `goat2-mesh` (RemoteCards hub for `includeRemote` card subscriptions; R-D S8, lane E approved the placement). One direction only: `goat2-mesh` never depends on `goat2-host`.
- `crates/goat2-host` -> `tokio-tungstenite` 0.28 (moved from dev-dependencies, same version; client side of remote card links to other goat2-hosts, R-D S9/S10; rustls/native-tls features only as the existing dev use already pulls, no new TLS stack). `goat2-mesh` stays transport-free (link state machine generic over a `CardSource` trait the host implements).
- `crates/goat2-host` (`mcp_servers`) -> `url` 2 (already in workspace, WHATWG URL validation matching v1 `McpServerUrl`); `skills` + `mcp_servers` reuse P3-V `secrets` (`FileSecretStore`, `goat2-secret-redaction`), no new crates. (W4-3)
- `crates/goat2-screen-cell` -> `libc` (Unix only, owner 2026-11-30): OS isolation of the cell child (setrlimit, no-new-privs / seccomp on Linux, sandbox profile on macOS via the existing system calls); no other new crate.
- `apps/mobile` -> the lifted v1 client packages (`packages/{contracts,shared,client-runtime,pen-protocol}`, `@goat2/*` since Stage 3 PR-4; formerly `packages/v1/*` as `@goat/*`). M-0 (owner 2026-11-30) kept them free of other `@goat2/*` packages; later cuts let them use `@goat2/client`, `@goat2/contracts-rs` and `@goat2/usage-model`. Target: `apps/mobile` -> `packages/contracts-rs` + the Pen `goat2` service client (binding decided by Part 4 R-A); the lifted packages removed piece by piece.
- `apps/mobile` and the lifted v1 client packages keep v1's toolchain package-local: TypeScript = `@tsc-rs/typescript` 0.8.0 (TS 7), tests = `vite-plus` 1.4.0; goat2 root pins (typescript 5.9.3, vite 8.4, vitest 5.1.2) unchanged. The pnpm catalog gains v1's mobile pins plus v1's overrides and 27 patch files for RN/Expo, byte-identical from v1.
- `apps/mobile` -> Expo SDK 58.0.x, react-native 0.88.0, react 19.3 (catalog, same as apps/web), React Navigation 7, expo-notifications, expo-widgets (`@clerk/expo`, `@clerk/expo-native-components`, `expo-auth-session`, and `goat-websocket` removed in R3 mobile cleanup). Builds: EAS development / preview / production + TestFlight (eas.json as v1); iOS native builds on macbookpro2 (CocoaPods + Xcode); Android builds on lidge only via `scripts/android-build.sh` (JDK 17 at ~/opt/jdk-17, SDK at ~/Android/Sdk; the script removes build leftovers after every run and keeps the last 5 APK/AAB outputs in ~/.cache/goat2/android-out/), never juns-macbook-pro (owner 2026-11-30).
- `crates/goat2-host` -> `cua-driver-contract` (goat-si/goat-cu, MIT, vendored at `vendor/cua-driver-contract` from rev `db24d9be` = release `cua-driver-rs-v0.73.1-goat.12`; owner pin 2026-12-10; vendored 2026-12-11 because goat-cu went private): the driver's own typed request/result records, at the same commit as the driver binary the host runs (P3-U). It brings `uniffi` 0.31 (runtime only, no bindgen in the build) and `schemars` 1.2. A path dependency outside the workspace members (no git+ source left in Cargo.lock): bump it only together with `cua::pin` and `scripts/fetch-cua-driver.sh` (a test keeps those two in step). `rmcp` gains its `client` + `transport-child-process` features (no new crate beyond `process-wrap`/`nix`) for the driver's MCP stdio. The driver itself is a separate process, never linked.
- `crates/goat2-fs-private` -> `libc` (cfg unix) only; `crates/goat2-host` and `crates/goat2-engine-acp` -> `goat2-fs-private` (P3-V, owner 2026-11-30). One direction: goat2-fs-private depends on no GOAT crate.
- `crates/goat2-host-screen` -> `image` 0.25 (default features off; `png` and `jpeg` only, pure Rust, MIT OR Apache-2.0; 2026-12-08): a `screen.phone()` observe screenshot that would not fit the cell's remaining image budget is decoded and re-encoded as a smaller JPEG, only after the privacy, lock and curtain checks pass. It brings `png`, `zune-jpeg`, `zune-core`, `fdeflate`, `miniz_oxide` 0.8, `bytemuck`, `byteorder-lite` and its color-management crates `moxcms`/`pxfm`.
- `crates/goat2-client-ffi` (layer 1) -> `goat2-client-core`, `serde` and `serde_json` with `raw_value` (workspace deps; Part 12 P12-9: one decode of each raw host frame on the phone's socket reader, unread fields kept as raw spans), `thiserror`, `uniffi` =0.33.0 (MPL-2.0; Part 12 P12-8, 2026-12-12): the phone's one Rust library (staticlib for iOS, cdylib for Android), exposing the client core to Swift and Kotlin. Library builds take only `macro-scaffolding` (`uniffi_core`, `uniffi_macros`, `uniffi_pipeline`); the binding generator (`uniffi_bindgen`, `clap`, `askama`, `goblin`, `cargo_metadata`) comes in only with the crate's `bindgen-cli` feature and its tests, never in the shipped library. It sits beside the host-only `uniffi` 0.31 runtime of `vendor/cua-driver-contract`; the two never link into one binary. Android adds JNA 5.17 (`apps/mobile/modules/goat-pen-rs/android/build.gradle`, once P12-9 links the module).
- `crates/goat2-client-cache` (layer 0, PRD Part 12 P12-10, 2026-12-12) -> `rusqlite` (workspace: the same bundled SQLite as `goat2-thread-store`) and `thiserror`; dev-only `tempfile` and `libc` (cfg unix, the external lock probe of its suspension test). It depends on no GOAT crate and nothing depends on it yet; the P12-8 UniFFI facade is its first consumer.
- `crates/goat2-repo-map` (layer 0, MCP `repo.map`, 2026-12-12) -> `tree-sitter` 0.27 and the grammars `tree-sitter-rust` 0.24, `tree-sitter-typescript` 0.23 (TypeScript and TSX; JavaScript parses with TSX), `tree-sitter-swift` 0.7, `tree-sitter-kotlin-ng` 1.1, `tree-sitter-go` 0.25 and `tree-sitter-python` 0.25, all MIT. They are C parsers built by `cc` (already in Cargo.lock), with no wasm, bindgen or dynamic loading. They bring `tree-sitter-language` (MIT) and `streaming-iterator` (MIT OR Apache-2.0). The crate also uses the workspace's `ignore`, `regex`, `serde`, `serde_json` and `thiserror`, and depends on no GOAT crate. `goat2-host-search` -> `goat2-repo-map` holds the process-wide `RepoMapService`, and `goat2-host-mcp-dispatch` -> `goat2-host-search` serves the `repo.map` handler (docs/internals/repo-map.md).
