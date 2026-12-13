# 00 Map

State: `real` = has working code, `stub` = placeholder, `legacy` = superseded, to remove.

| Path | Lang | Purpose | Lane | State |
|---|---|---|---|---|
| `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` | - | Rust workspace (edition 2024, toolchain 1.95), no `[patch]`; `Cargo.lock` committed (binary workspace) | owner | real |
| `crates/goat2-contracts` | Rust | Wire + disk types (card, 14 log events, frames, TurnItem subset, capability flags, limits). Generates TS + JSON Schema into `packages/contracts-rs/` | C | done: 15 events, frames, commands, BotProfile, v1 names, freeze rule, 73+ fixtures |
| `crates/goat2-thread-store` | Rust | `~/.goat2*/threads/<id>/` folders, `goat.jsonl` append, card fold, `cards.sqlite` index, `(epoch, seq)` reads, pages, blobs | A | **done for Part 1** (`13fd36b`, reviews 11-14 PASS): format v1 frozen; 1,000 threads warm 2.9 ms / rebuild 104 ms / unclean 236 ms (quiet M5 Max); in-run append 3.8 ms, 20 threads 8.0 ms / ~2,350/s (group commit); 91 tests |
| `crates/goat2-engine-api` | Rust | Engine seam: trait + types every driver implements (start, start_turn, steer, interrupt, answer_request, group RSS, events) | E | real: Part 2 additions `6943b67`; sign-in/install, auth_respond, continuations (E) |
| `crates/goat2-engine-codex` | Rust | Codex app-server driver on pinned JSON Schema (`schema/codex-0.167.0/`), process group, steer/turn results | B | real: driver + host wiring `3debd30`, probe `ca2b097`, per-instance homes `0005ccb`, sign-in via Codex login `2219cf1` |
| `crates/goat2-parity` | Rust | v1 behaviour scenarios (recorded sessions) runnable against v1 and GOAT 2 | D | real: Part 1 v1 parity `cb60db2` (14 PASS), GOAT 2 real-host Codex parity `3ef59c5` (9 PASS) |
| `crates/goat2-host` | Rust (bin `goat2-host`) | The host: mailbox/lane, caps, follow-ups, child wake, restart settlement, MCP (`rmcp`), WebSocket API | E | real: host `635e915`, providers `1a7ef85`, write-failure fence `1348bab`, continuations/runless requests `761e737`, Codex/Claude/ACP factories registered |
| `packages/contracts-rs` | TS (generated) | TS types + JSON Schema from goat2-contracts. Never hand-edit | C | generated (`a2c6b7c`) |
| `apps/web` | TS/React | Desktop/Web UI governed by root `DESIGN.md` (pure carbon Light / OLED Dark, dual `14px` left-arc panes, 9 rail modes, unified `Fleet`, 4-group/10-page single-column Settings, TipTap 3 Live WYSIWYG Memory), wired to `goat2-host` over WebSocket (`packages/contracts-rs`) | F / UI | real: Phase 1 Desktop shipped (zero stubs on shipped surfaces; the `src/planned/` registry was retired 2026-12-10, see [60_planned.md](60_planned.md)) |
| `apps/desktop` | TS/Electron | Window shell; spawns and supervises `goat2-host` (target: or attaches to the machine's running one); packages GOAT 2 (Dev) | G | real: v1 desktop lift `1212962`, mac-studio Dev builds `d8fc0b4`, login-shell PATH + Restart Host `ba5ef66` |
| ~~`apps/server`~~ | - | removed `5d9368c` | - | gone |
| `packages/contracts` | TS | `@goat2/contracts`: the lifted v1 Effect Schema contracts (formerly `packages/v1/contracts`, Stage 3 PR-4) | F | real, keep until UI only needs contracts-rs |
| `packages/shared` | TS | `@goat2/shared`: lifted v1 shared helpers (formerly `packages/v1/shared`) | F | real |
| `packages/client-runtime` | TS | `@goat2/client-runtime`: lifted v1 client runtime used by mobile (formerly `packages/v1/client-runtime`) | F | real |
| `packages/pen-protocol` | TS | `@goat2/pen-protocol`: Pen wire + client (formerly `packages/v1/pen-protocol`) | F | real |
| `packages/provider-icons` | TS | Real provider marks from v1 + `ProviderChip` | F | real |
| `packages/runtime-stamp` | TS | RuntimeStamp schema | F | real |
| `packages/motion` | TS | `@goat2/motion`: pure, layout-free motion core (tokens, MotionClock with the 20 s rest and zero idle frames, idle governor, grapheme-safe streaming text reveal, shimmer arbiter, media reveal); web binds it in `apps/web/src/motion/`, mobile still reads the token/shimmer subset from `@goat2/client/motion` | F | real |
| `packages/bot-face` | TS | Face poses + motion tokens | F | real |
| `DESIGN.md` | md | Canonical UI design philosophy, token table, chrome, Settings IA, Memory, motion & stability SSOT | owner | real |
| `design/paper/part1/` | - | Historical Part 1 Paper exports (reference only; superseded by root `DESIGN.md` for Phase 1 Desktop) | owner | legacy |
| `scripts/paper-parts.py` | Py | Historical Paper export generator: one parts text, written as `apps/web/src/paper/parts/<board>.tsx` and re-exported from `parts.tsx` | F | legacy |
| `scripts/build-dev-app.sh` | sh | Build + install GOAT 2 (Dev), only from `goat2`, gate: `pnpm -r typecheck` + `cargo test --workspace --locked` | G | real (`1212962`) |
| `docs/` | md | DECISIONS, MOTION, PROVENANCE, lanes, parity, structure (`docs/DESIGN.md` redirects to root `DESIGN.md`) | owner + lanes | real |
| `structure/` | md | This SSOT | owner | real |

## Part 2 additions (status 2026-11-29)
| Path | Lang | Role | Lane | State |
|---|---|---|---|---|
| `crates/goat2-engine-sdk` | Rust | Driver for Cursor, OpenCode (1.x and 2 via v1's version selector), Muse over `apps/engine-helper`; Pi/OmO RPC driven directly | P2-S | on `goat2_engine_sdk` |
| `crates/goat2-engine-claude` | Rust | Claude CLI stream-json driver, sign-in in a pty, background wake turns | P2-A | real: `c96ce92`, host `209587b`, sign-in `5a6cb3a` |
| `crates/goat2-engine-acp` | Rust | ACP driver on Zed `agent-client-protocol` + registry (Grok, fx, Antigravity, registry agents) | P2-B | real: `a12d6c5`; host registers grok/fx/antigravity `86dab7e`; registry agents not yet registered in host |
| `crates/goat2-acp-mcp-bridge` | Rust (lib + bin) | v1 `goat acp-mcp-bridge`: stdio MCP <-> GOAT HTTP MCP for agents without HTTP MCP; deps tokio/reqwest/serde_json only, no goat2-* deps; credential via env `GOAT_ACP_MCP_AUTHORIZATION`, never argv | P2-B | real: `a12d6c5` |
| `apps/engine-helper` | Node/TS | One helper process per thread wrapping the Node-only SDKs; protocol `apps/engine-helper/PROTOCOL.md` | P2-S | on `goat2_engine_sdk` |


## Added 2026-11-29

| Piece | Lang | What | Lane |
|---|---|---|---|
| `crates/goat2-host/src/worktree/` | Rust | runs the `git` program (no libgit2); owns the managed folder `<data dir>/worktrees` (override `worktreesDirectory`); create/remove/list, start-from-origin fetch, preparation log, setup script, preflight; card wiring after C5 | P5-W |
| `crates/goat2-host-terminal/src/terminal/` | Rust | terminals in herdr-core (crate goat2-host-terminal; the WebSocket glue stays at crates/goat2-host/src/terminal/ws.rs) `hc` (bundled pinned `hc`, labels `goat2.thread` / `goat2.data`; touches only its own labelled terminals) | P3-T |
| `packages/agent-cursor` | TS | one cursor spec (`cursorSpec.json`, theme `goat.default`), goat-cu cursor-motion port (vendored MIT source), v1 cursor ordering on `AgentCursorSnapshot`; no runtime deps | P3-K |

| `apps/web/src/notifications/` | TS | thread notification coordinator over cards, prefs, dock badge; no notification for the thread being viewed (71 I-11) | P5-N |
| `apps/desktop/src/preview/` | TS | built-in browser manager (tab life, input, CDP control session); per-thread tab list interim in web localStorage until lane C's BrowserSurface/SpaceState + host tab list | P3-B |
| `crates/goat2-host/src/files/` | Rust | workspace folder listings (v1 WorkspaceEntries.list port), git ignore answers in-process (ignore crate + git index reader, no git process), watches only folders a Files tab has open (one OS watch per folder, zero at start, notify behind WatchBackend) | P3-F |
| `crates/goat2-host/src/checkpoint/` | Rust | runs git; refs `refs/goat/checkpoints/<base64url thread>/turn/<n>`; baseline before each run, durable turn reservation before run.finished, seal + file lists at run end; cache `threads/<id>/checkpoints/index.json` rebuildable from refs | P3-D |
| `crates/goat2-host/src/cua/` | Rust | computer use: the pinned goat-cu `cua-driver` (release `cua-driver-rs-v0.73.1-goat.12`, `pin.rs`, fetched from the public mirror goat-si/goat-cu-releases + verified by `scripts/fetch-cua-driver.sh`; contract crate vendored in `vendor/cua-driver-contract`) runs as the host's own child (`mcp --direct --embedded`: TCC belongs to the app the host runs in, cleared environment, standard mode, unrestricted locked off); typed calls through goat-cu's `cua-driver-contract`; the v1 capability manifest (ADR-0022) is its launch-time ceiling and the host refuses undeclared tools before sending; `check_permissions` -> `computer_use_permission_missing` + nextStep. Driver guards are wired, never re-implemented | P3-U |
| `crates/goat2-fleet/` | Rust | this-device measurement (libc load/CPU/memory/disk reads moved unchanged from goat2-host pressure.rs; host keeps the pressure classification) and HostSample / FleetSnapshot / FleetSummary (256 B) building; host serves `subscribe_fleet` from it. MachineRef = persisted random device id in the data dir (v1 environment-id), hostname is display only; R-D maps Pen node ids to it; placement (placer steps over the goat2-control placement record: fixed key + target per attempt, unknown pinned, settle/recover) and admission (target admit in v1 order, per-machine maxThreads refusal); pure logic, the host wires control + fleet | R-E, R-H |
| `pen/` | Go (own go.mod) | Pen 2 node + relay + contract, lifted from v1 Pen, built into `goat2-pen`; the host talks to it only over its control socket. Names: `goat2-pen`, `GOAT2_PEN_*`, `~/.goat2/pen` (Dev: `~/.goat2-dev/pen`, `si.goat.goat2.dev.pen`); v1 Pen untouched | R-D |
| `crates/goat2-control/` | Rust | control record: openraft 0.10 state machine (bot owner leases + fencing, placement attempts + desired state, schedule fire receipts, inbox index ids/order only, home_node_id + lineage), log/state-machine stores (`~/.goat2/control` later), RaftNetworkV2 over a `ControlTransport` trait (host passes goat2-mesh `goat2.raft` later) | R-I |
| `crates/goat2-host-forge` | Rust | Native forge providers, contracts and credential-bound requests | P3-G |
| `crates/goat2-screen-cell` | Rust (bin) | one `rquickjs` child per thread for `goat_screen_run` cells: bounded versioned stdio protocol, 16 MiB QuickJS heap, OS sandbox, native capabilities only through the host; the host `screen` module owns the supervisor, refs, receipts and engine adapters | P3-S |
| `crates/goat2-host-ws/src/ws/peer/` | Rust | the peer router: Pen-delivered streams only (never a TCP listener, never the UI token), read-only cards for other members of this mesh; `PeerAccess::peer_may` is the one access check | R-D |
| `crates/goat2-host/src/skills/` | Rust | global skills inventory (`<data dir>/skills/<folder>/SKILL.md`, frontmatter parse, list/rescan/remove, disabled list in settings, turn read budgets) | W4-3 |
| `crates/goat2-host/src/mcp_servers/` | Rust | external MCP server store & validation (stdio/HTTP URL rules, reserved built-in `"goat"` rejection, secret `env`/`headers` persisted in P3-V `FileSecretStore`, redacted wire view) | W4-3 |
| `crates/goat2-fs-private` | Rust | one atomic owner-only file write (`write_private`: exclusive 0600 temp with O_NOFOLLOW, fsync, rename, folder fsync) for every secret-bearing file (providers settings, ACP Grok key and auth_state, phones.json); no other code writes those files directly | P3-V |
| `apps/mobile` | TS/React Native (Expo SDK 58.0.x, RN 0.88, React 19.3, React Navigation 7; 10 native modules in `modules/`) | GOAT mobile app lifted from v1 `apps/mobile` @916b5ccc (2,448 files; 14 test/config files adapted for paths, listed in PROVENANCE). Still speaks the v1 hub-proxy / orchestration protocol, not connected to goat2-host yet; seams and their GOAT 2 replacements in `docs/lanes/PART9.md` "M-0 inventory" | M-0, then M-A..M-H |
| `packages/v1/*` | TS | v1 workspace closure (4 packages, names kept `@goat/*`): client-runtime, contracts, shared, pen-protocol (the ten source-control-* packages were removed with the forge helper in Forge Track B Step 6B). Provider metadata lives in `packages/goat2-client/src/provider-meta/`; web settings schemas live under `apps/web/src/lib/providers/` | M-0 |
| `scripts/lib/{brand-assets,node-runtime,public-config,third-party-licenses}.ts`, `third-party-licenses/`, `third-party-licenses.config.json`, `assets/{dev,nightly,prod}/`, `apps/server/src/device/deviceToolVersions.json`, `native/libghostty-vt/LICENSE`, `apps/web/src/i18n/GENERALTRANSLATION-ICU-NOTICES` | - | v1 support files for `apps/mobile` (licenses, brand assets, config loader), verbatim | M-0 |

## Planned 2026-12-03 (PART_HOT)

| Path | Lang | What | Lane | State |
|---|---|---|---|---|
| `crates/goat2-host-*` | Rust | layered crates split out of `goat2-host` (kit, api, peer, store, testkit, then 17 feature crates); table and rules in [41_host_crates.md](41_host_crates.md) | PART_HOT | planned |
