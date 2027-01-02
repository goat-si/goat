# 00 Map

State: `real` = has working code, `stub` = placeholder, `legacy` = superseded, to remove.

| Path | Lang | Purpose | Lane | State |
|---|---|---|---|---|
| `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` | - | Rust workspace (edition 2024, toolchain 1.95), no `[patch]`; `Cargo.lock` committed (binary workspace) | owner | real |
| `crates/goat2-contracts` | Rust | Wire + disk types (card, log events, frames, TurnItem subset, capability flags, limits). Generates TS + JSON Schema into `packages/contracts-rs/` | C | real |
| `crates/goat2-usage` | Rust | Provider usage types and pure parsers, shared 1:1 with OpenCodex (serde and serde_json only) | C | real (F-03) |
| `crates/goat2-thread-store` | Rust | `~/.goat2*/threads/<id>/` folders, `goat.jsonl` append, card fold, `cards.sqlite` index, `(epoch, seq)` reads, pages, blobs | A | **done for Part 1** (`13fd36b`, reviews 11-14 PASS): format v1 frozen; 1,000 threads warm 2.9 ms / rebuild 104 ms / unclean 236 ms (quiet M5 Max); in-run append 3.8 ms, 20 threads 8.0 ms / ~2,350/s (group commit); 91 tests |
| `crates/goat2-engine-api` | Rust | Engine seam: trait + types every driver implements (start, start_turn, steer, interrupt, answer_request, group RSS, events) | E | real: Part 2 additions `6943b67`; sign-in/install, auth_respond, continuations (E) |
| `crates/goat2-engine-codex` | Rust | Codex app-server driver on pinned JSON Schema (`schema/codex-0.180.0/`), process group, steer/turn results | B | real: driver + host wiring `3debd30`, probe `ca2b097`, per-instance homes `0005ccb`, sign-in via Codex login `2219cf1` |
| `crates/goat2-parity` | Rust | v1 behaviour scenarios (recorded sessions) runnable against v1 and GOAT 2 | D | real: Part 1 v1 parity `cb60db2` (14 PASS), GOAT 2 real-host Codex parity `3ef59c5` (9 PASS) |
| `crates/goat2-host` | Rust (bins `goat2-host`, `goat2`) | Facade and composition root: listener, start and stop, Pen service, logging, the `goat2-host` and `goat2` binaries. The work lives in the `goat2-host-*` crates ([41_host_crates.md](41_host_crates.md)) | E | real: host `635e915`, providers `1a7ef85`, write-failure fence `1348bab`, continuations/runless requests `761e737`, Codex/Claude/ACP factories registered |
| `packages/contracts-rs` | TS (generated) | TS types + JSON Schema from goat2-contracts. Never hand-edit | C | generated (`a2c6b7c`) |
| `apps/web` | TS/React | Desktop/Web UI governed by root `DESIGN.md` (pure carbon Light / OLED Dark, dual `14px` left-arc panes, 9 rail modes, unified `Fleet`, single-column Settings, TipTap 3 Live WYSIWYG Memory), wired to `goat2-host` over WebSocket (`packages/contracts-rs`) | F / UI | real: Phase 1 Desktop shipped (zero stubs on shipped surfaces; the `src/planned/` registry was retired 2026-12-10, see [60_planned.md](60_planned.md)) |
| `apps/desktop` | TS/Electron | Window shell; spawns and supervises `goat2-host`, or attaches to the machine's running one; packages GOAT 2 (Dev), (Nightly) and Stable | G | real: v1 desktop lift `1212962`, mac-studio Dev builds `d8fc0b4`, login-shell PATH + Restart Host `ba5ef66` |
| `apps/mobile-ios` | Swift | Native iOS app over `crates/goat2-client-ffi` | - | real |
| `apps/mobile-android` | Kotlin | Native Android app over `crates/goat2-client-ffi` | - | real |
| `apps/android-bridge` | Kotlin | Separate Android app (GOAT Bridge) that lets a paired computer read and use the phone; shares no code with `apps/mobile-android` | - | real |
| `apps/chrome-extension` | TS | Chrome extension behind the host's Chrome bridge (`crates/goat2-host-screen/src/chrome_bridge`) | - | real |
| `apps/server` | - | The Node server was removed in `5d9368c`; only the pinned `src/device/deviceToolVersions.json` is left | - | data only |
| `packages/contracts` | TS | `@goat2/contracts`: the lifted v1 Effect Schema contracts (formerly `packages/v1/contracts`, Stage 3 PR-4) | F | real, keep until UI only needs contracts-rs |
| `packages/shared` | TS | `@goat2/shared`: lifted v1 shared helpers (formerly `packages/v1/shared`) | F | real |
| `packages/pen-protocol` | TS | `@goat2/pen-protocol`: Pen wire + client (formerly `packages/v1/pen-protocol`) | F | real |
| `packages/provider-icons` | TS | Real provider marks from v1 + `ProviderChip` | F | real |
| `packages/goat2-client` | TS | `@goat2/client`: platform-neutral client core of the Web/Desktop UI; the native apps use `crates/goat2-client-core` | - | real |
| `packages/goat2-features` | TS | `@goat2/features`, used by `apps/web` | - | real |
| `packages/usage-model` | TS | `@goat2/usage-model`, used by `apps/web` | - | real |
| `packages/browser-core` | TS | Browser code shared by `apps/desktop` and `apps/chrome-extension` | - | real |
| `packages/channels-bridge` | TS | `@goat2/channels-bridge` | - | real |
| `packages/secret-redaction` | TS + JSON | The single redaction ruleset `rules.json` and its TS engine; the Rust engine is `crates/goat2-secret-redaction` | P3-V | real |
| `packages/runtime-stamp` | TS | RuntimeStamp schema | F | real |
| `packages/motion` | TS | `@goat2/motion` provides the layout-free motion core (tokens, MotionClock with the 20 s rest and zero idle frames, idle governor, grapheme-safe streaming text reveal, shimmer arbiter, media reveal). Web binds it in `apps/web/src/motion/`. | F | real |
| `packages/bot-face` | TS | Face poses + motion tokens | F | real |
| `DESIGN.md` | md | Canonical UI design philosophy, token table, chrome, Settings IA, Memory, motion & stability SSOT | owner | real |
| `scripts/paper-parts.py` | Py | Historical Paper export generator: one parts text, written as `apps/web/src/paper/parts/<board>.tsx` and re-exported from `parts.tsx` | F | legacy |
| `scripts/build-dev-app.sh` | sh | Build + install GOAT 2 (Dev), (Nightly) or Stable (`--channel`); `--with-tests` adds the gate `pnpm -r typecheck` + `cargo test --workspace --locked` | G | real (`1212962`) |
| `docs/` | md | DECISIONS, MOTION, PROVENANCE, lanes, parity, structure (`docs/DESIGN.md` redirects to root `DESIGN.md`) | owner + lanes | real |
| `docs/structure/` | md | This SSOT | owner | real |

## Part 2 additions (status 2026-11-29)
| Path | Lang | Role | Lane | State |
|---|---|---|---|---|
| `crates/goat2-engine-sdk` | Rust | Native drivers for Muse and for Pi/OmO RPC; no Node helper (`apps/engine-helper` was deleted in #5211) | P2-S | real |
| `crates/goat2-engine-opencode` | Rust | Native OpenCode driver (`opencode serve` 1.x and 2.x over HTTP and SSE) | P2-S | real |
| `crates/goat2-engine-claude` | Rust | Claude CLI stream-json driver, sign-in in a pty, background wake turns | P2-A | real: `c96ce92`, host `209587b`, sign-in `5a6cb3a` |
| `crates/goat2-engine-acp` | Rust | ACP driver on Zed `agent-client-protocol` + registry (Grok, fx, Antigravity, registry agents) | P2-B | real: `a12d6c5`; host registers grok/fx/antigravity `86dab7e` and ACP registry agents (`acpRegistry` instances) |
| `crates/goat2-acp-mcp-bridge` | Rust (lib + bin) | v1 `goat acp-mcp-bridge`: stdio MCP <-> GOAT HTTP MCP for agents without HTTP MCP; its one goat2-* dependency is `goat2-secret-redaction`; credential via env `GOAT_ACP_MCP_AUTHORIZATION`, never argv | P2-B | real: `a12d6c5` |


## Added 2026-11-29

| Piece | Lang | What | Lane |
|---|---|---|---|
| `crates/goat2-host-worktree/`, `crates/goat2-host-worktree-runtime/` | Rust | runs the `git` program (no libgit2); owns the managed folder `<data dir>/worktrees` (override `worktreesDirectory`); create/remove/list, start-from-origin fetch, preparation log, setup script, preflight; card wiring after C5 | P5-W |
| `crates/goat2-host-terminal/src/terminal/` | Rust | terminals in herdr-core (crate goat2-host-terminal; the WebSocket glue is in crates/goat2-host-ws) `hc` (bundled pinned `hc`, labels `goat2.thread` / `goat2.data`; touches only its own labelled terminals) | P3-T |
| `packages/agent-cursor` | TS | one cursor spec (`cursorSpec.json`, theme `goat.default`), goat-cu cursor-motion port (vendored MIT source), v1 cursor ordering on `AgentCursorSnapshot`; no runtime deps | P3-K |

| `apps/web/src/notifications/` | TS | thread notification coordinator over cards, prefs, dock badge; no notification for the thread being viewed (71 I-11) | P5-N |
| `apps/desktop/src/preview/` | TS | built-in browser manager (tab life, input, CDP control session); per-thread tab list interim in web localStorage until lane C's BrowserSurface/SpaceState + host tab list | P3-B |
| `crates/goat2-host-assets/src/files/` | Rust | workspace folder listings (v1 WorkspaceEntries.list port), git ignore answers in-process (ignore crate + git index reader, no git process), watches only folders a Files tab has open (one OS watch per folder, zero at start, notify behind WatchBackend) | P3-F |
| `crates/goat2-host-checkpoint/` | Rust | runs git; refs `refs/goat/checkpoints/<base64url thread>/turn/<n>`; baseline before each run, durable turn reservation before run.finished, seal + file lists at run end; cache `threads/<id>/checkpoints/index.json` rebuildable from refs | P3-D |
| `crates/goat2-host-cua/` | Rust | computer use: the pinned goat-cu `cua-driver` (release and commit in `pin.rs`, fetched from the public release repo goat-si/goat-cu + verified by `scripts/fetch-cua-driver.sh`; contract crate vendored in `vendor/cua-driver-contract`) runs as the host's own child (`mcp --direct --embedded`: TCC belongs to the app the host runs in, cleared environment, standard mode, unrestricted locked off); typed calls through goat-cu's `cua-driver-contract`; the v1 capability manifest (ADR-0022) is its launch-time ceiling and the host refuses undeclared tools before sending; `check_permissions` -> `computer_use_permission_missing` + nextStep. Driver guards are wired, never re-implemented | P3-U |
| `crates/goat2-fleet/` | Rust | this-device measurement (libc load/CPU/memory/disk reads moved unchanged from goat2-host pressure.rs; host keeps the pressure classification) and HostSample / FleetSnapshot / FleetSummary (256 B) building; host serves `subscribe_fleet` from it. MachineRef = persisted random device id in the data dir (v1 environment-id), hostname is display only; R-D maps Pen node ids to it; placement (placer steps over the goat2-control placement record: fixed key + target per attempt, unknown pinned, settle/recover) and admission (target admit in v1 order, per-machine maxThreads refusal); pure logic, the host wires control + fleet | R-E, R-H |
| `crates/goat2-pen-{proto,net,discovery,store,node,relay,cli,testkit}`, `pen/` | Rust; `pen/` holds the contract, conformance vectors and install scripts | Pen 2 node + relay, ported from Go (the Go node was removed in #7588); the host runs it as `goat2-pen-rust` and talks to it over its control socket. Names: `goat2-pen`, `GOAT2_PEN_*`, `~/.goat2/pen` (Dev: `~/.goat2-dev/pen`, `si.goat.goat2.dev.pen`); v1 Pen untouched | R-D |
| `crates/goat2-control/` | Rust | control record: openraft 0.10 state machine (bot owner leases + fencing, placement attempts + desired state, schedule fire receipts, inbox index ids/order only, home_node_id + lineage), log/state-machine stores (`<data dir>/control`), RaftNetworkV2 over a `ControlTransport` trait (the host passes its mesh transport) | R-I |
| `crates/goat2-host-forge` | Rust | Native forge providers, contracts and credential-bound requests | P3-G |
| `crates/goat2-screen-cell` | Rust (bin) | one `rquickjs` child per thread for `goat_screen_run` cells: bounded versioned stdio protocol, 16 MiB QuickJS heap, OS sandbox, native capabilities only through the host; the host `screen` module owns the supervisor, refs, receipts and engine adapters | P3-S |
| `crates/goat2-host-ws/src/ws/peer/` | Rust | the peer router: Pen-delivered streams only (never a TCP listener, never the UI token), read-only cards for other members of this mesh; `PeerAccess::peer_may` is the one access check | R-D |
| `crates/goat2-host-skills/` | Rust | global skills inventory (`<data dir>/skills/<folder>/SKILL.md`, frontmatter parse, list/rescan/remove, disabled list in settings, turn read budgets) | W4-3 |
| `crates/goat2-host-gateway/src/mcp_servers/` | Rust | external MCP server store & validation (stdio/HTTP URL rules, reserved built-in `"goat"` rejection, secret `env`/`headers` persisted in P3-V `FileSecretStore`, redacted wire view) | W4-3 |
| `crates/goat2-engine-api/src/private_fs.rs` (was `crates/goat2-fs-private`) | Rust | one atomic owner-only file write (`write_private`: exclusive 0600 temp with O_NOFOLLOW, fsync, rename, folder fsync) for every secret-bearing file (providers settings, ACP Grok key and auth_state, phones.json); no other code writes those files directly | P3-V |
| `crates/goat2-bot-face` | Rust | the 3D bot face of the iOS and Android apps: engine (states, moves, touch, outlines) and the function that picks the face state. Pair of `packages/bot-face/src/engine` and `packages/goat2-client/runtime/goatBot/face.ts`: same rig file, same golden files. Exposed by `crates/goat2-client-ffi/src/bot_face_ffi.rs` | F2 |
| `scripts/lib/{brand-assets,node-runtime,public-config,third-party-licenses}.ts`, `third-party-licenses/`, `third-party-licenses.config.json`, `assets/{dev,nightly,prod}/`, `apps/server/src/device/deviceToolVersions.json`, `native/libghostty-vt/LICENSE`, `apps/web/src/i18n/GENERALTRANSLATION-ICU-NOTICES` | - | v1 support files (licenses, brand assets, config loader), verbatim | M-0 |

## Other crates

| Path | Lang | What | Lane | State |
|---|---|---|---|---|
| `crates/goat2-host-*` | Rust | layered crates split out of `goat2-host`; table and rules in [41_host_crates.md](41_host_crates.md) | PART_HOT | real |
| `crates/goat2-client-{core,cache,markdown,rich,wire}` | Rust | client projection core, conversation cache, incremental Markdown, rich content and wire utilities of the native apps | Part 12 | real |
| `crates/goat2-client-ffi` | Rust | the phones' one library: exposes the client crates, `goat2-bot-face` and `goat2-mobile-transport` to Swift and Kotlin | Part 12 | real |
| `crates/goat2-mobile-transport` | Rust | Pen 2 and QUIC transport of the native apps | Part 9 | real |
| `crates/goat2-mesh` | Rust | mesh state: remote cards, links, bindings (no transport of its own) | R-D | real |
| `crates/goat2-memory` | Rust | Markdown-first memory and its sync engine | - | real |
| `crates/goat2-board` | Rust | thread board: engine and file store | - | real |
| `crates/goat2-repo-map` | Rust | `repo.map` outline ([repo-map.md](../internals/repo-map.md)) | - | real |
| `crates/goat2-aside-acp` | Rust (bin `aside-acp`) | ACP stdio bridge for Aside | - | real |
| `crates/goat2-phone` | Rust | client of the `agent-iphone` sidecar | - | real |
| `crates/goat2-sandbox` | Rust (bin `goat2-sandbox-exec`) | OS sandbox policy compiler and launcher | - | real |
| `crates/goat2-secret-redaction` | Rust | Rust engine over `packages/secret-redaction/rules.json` | P3-V | real |
| `crates/goat2-state-kernels`, `formal/` | Rust, TLA+ | pure rules of five safety-critical decisions with Kani proofs and TLA+ models | - | real |
