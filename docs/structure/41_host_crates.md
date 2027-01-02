# 41 Host crates (the completed split of goat2-host)

State: **done**. Owner decision 2026-12-03 evening; plan and lane rules in `docs/lanes/PART_HOT.md` (Fable 5.2 review of `a9bed88c6ae` + public research). As of `origin/goat2` `da30c811409` (2026-12-05) all 31 split crates are real: Waves 0a, 0b, 1a, 1b and 1c moved the feature modules, and Wave 2 (design in `docs/lanes/PART_HOT_W2.md`) moved core, ws, mcp, cli and the ports between them, finishing with W2-core `e152788a075`. The facade's `crates/goat2-host/src` is down to 17,291 lines of .rs (527k before the split). Each row below names the wave and squash SHA that landed it and describes that landing: line counts, and modules said to stay in the facade, may have moved since. Layers are those of `926123a41db` (2027-01-02); `40_deps.md` describes the dependency graph.

## Why

Before the split `goat2-host` was about 610k lines (src 527k in 445 files, tests 85k). Any host change rebuilt and retested all of it, host merge gates took 10-20 minutes, and lanes collided in the same files. Splitting the leaves out means a feature lane builds and tests only its own crate plus the facade.

## Layers

```mermaid
flowchart BT
  subgraph L1["L1 base"]
    kit["goat2-host-kit"]
    hapi["goat2-host-api (types only)"]
    peer["goat2-host-peer"]
    hstore["goat2-host-store"]
    mcpcat["goat2-host-mcp-catalog"]
    testkit["goat2-host-testkit (dev only)"]
  end
  subgraph L2["L2 features"]
    secrets["-secrets"]; checkpoint["-checkpoint"]; skills["-skills"]; channels["-channels"]
    speech["-speech"]; diag["-diagnostics"]; screen["-screen"]; assets["-assets"]
    engines["-engines"]; worktree["-worktree"]; memory["-memory"]; search["-search"]; gateway["-gateway"]
    device["-device"]; service["-service"]; mediagen["-media-gen"]
  end
  subgraph L3["L3 features on features"]
    cua["-cua"]; projects["-projects"]; forge["-forge"]; terminal["-terminal"]; mesh["-mesh"]; connectors["-connectors"]
  end
  subgraph L4["L4 ports"]
    ports["-ports (WsHost, McpHost)"]
  end
  subgraph L5["L5 host parts"]
    core["-core"]; mcp["-mcp"]; cli["-cli"]
  end
  subgraph L6["L6 above core"]
    ws["-ws"]; bot["-bot"]; cloud["-cloud"]; scheduler["-scheduler"]; slack["-slack"]
    controlrt["-control-runtime"]; worktreert["-worktree-runtime"]
  end
  dispatch["L7 goat2-host-mcp-dispatch (the MCP effects: McpSurface, impl McpHost)"]
  facade["L8 goat2-host (facade: server, Pen service, logging, bins, tests)"]
  L2 --> L1
  cua --> screen
  projects --> worktree
  projects --> assets
  projects --> terminal
  core --> mcp
  forge --> worktree
  forge --> secrets
  forge --> assets
  terminal --> engines
  mesh --> memory
  L4 --> L3
  L5 --> L4
  L6 --> L5
  dispatch --> L6
  facade --> dispatch
```

| Crate | Layer | Holds (from `goat2-host/src`) | Lines (src, at `da30c811409`) | State |
|---|---|---|---|---|
| `goat2-usage` | 0 | F-03 (not from `goat2-host/src`): provider usage as data, shared 1:1 with OpenCodex. The usage, rate limit and ledger types, RFC 3339 time parsing, and the pure parsers of Claude, Codex, Grok, Antigravity and Muse usage. serde and serde_json only, no file, clock, process or network access, and it builds for `wasm32-wasip1`. goat2-contracts and the engine crates re-export it at the old paths | 3.5k | in place |
| `goat2-host-kit` | 1 | util, stall, pressure, http_guard + auth, settings, keep_awake, staging (`make_staging_private`, from server.rs); W2-boot: `build_info` (runtime build stamp, set by the facade's entry points) and `net` (`bind_exclusive`, `PortGuard`, `bound_send_buffer` from server.rs and ws/mod.rs); R-FP-5: `data_dir` (`prepare_data_dir`) and `owner_log` (the owner generation log) from server.rs, P1-12: `shell_environment` (the login-shell environment `main` reads before the runtime starts), and `owner_acl` re-exported from goat2-engine-api (layer 0, with `private_fs`) | 7.0k | real (0a, `1cfc19032f8`; W2-boot, `1cccd56f116`) |
| `goat2-host-testkit` | 1 (dev) | private_tempdir, test_self_exe | 0.3k | real (0a, `1cfc19032f8`) |
| `goat2-host-api` | 1 | data types of api/commands, envelope, memory_search, Args/enums of api.rs, plus `AppImage` (from screen/app_port.rs; `SurfaceResult` holds it). `WsHost`, `McpHost`, `HtmlRenderArgs` (html_render limits) and `HostDiagnosticsArgs` (diagnostics log level) moved to goat2-host-ports in W2-ports, whose `api` module re-exports this crate beside them | 2.6k | real (0b, `d70b631b4fc`) |
| `goat2-host-peer` | 1 | ws/peer.rs protocol types and constants, OverflowTrigger, PeerRpc*, PeerDialer; W2-boot: `access` (`PeerAccess`, the peer gate, with its `DrainSource` port that `MachineDrainRegistry` implements), `hello` (`this_hello` and the remote_links hello check), `pen` (`SERVICE`, `pen_channel`, `pen_node` from pen_service.rs) | 2.7k | real (0b, `c36d2fcacdd`; W2-boot, `1cccd56f116`) |
| `goat2-host-store` | 1 | store/mod.rs (ThreadStore, LaneAStore) | 1.1k | real (0b, `5b43a4bb28c`) |
| `goat2-host-mcp-catalog` | 1 | W2-catalog: the MCP catalog (the catalog files and functions of `docs/lanes/PART_HOT_W2.md` §2) | 0.7k | real (W2-catalog, `586f000aa65`) |
| `goat2-host-secrets` | 2 | secrets; W2-ports: `redact` is a module (the shared ruleset re-exported, plus `redact_value` and the sorted walkers from `control/mod.rs`) | 11.4k | real (1a, `b9f6d8bd22a`; W2-ports, `41862c39670`) |
| `goat2-host-checkpoint` | 2 | checkpoint | 9.4k | real (1a, `513b52078b8`) |
| `goat2-host-skills` | 2 | skills | 5.8k | real (1a, `d0e04217424`) |
| `goat2-host-channels` | 2 | channels | 11.7k | real (1a, `f3edaeec3c8`) |
| `goat2-host-speech` | 2 | speech | 5.6k | real (1a, `744bd3c00cf`) |
| `goat2-host-diagnostics` | 2 | diagnostics, and `HostDiagnostics` (W2-boot; its snapshot reads `build_info`) | 5.3k | real (1a, `2eb4e04a5be`; W2-boot, `1cccd56f116`) |
| `goat2-host-screen` | 2 | screen + cursor | 29.6k | real (1c, `85a43493ae1`) |
| `goat2-host-assets` | 2 | assets + files + html_render (one cycle) | 20.3k | real (1c, `8a105da82e6`) |
| `goat2-host-engines` | 2 | engine (mod, sdk, claude, codex, fake, acp), providers (mod, settings, usage_ledger, workspace), `SigninLink` and the `ProvidersHost` port (W2-engines: `Providers` takes `&dyn ProvidersHost`, `Host` implements it in `core/providers_host.rs`; Host-building providers tests stay in the facade's `providers/host_tests.rs`); same-layer dependency on goat2-host-skills | 23.0k | real (1b, `82ec6da6158`; W2-engines, `2d414e33078`) |
| `goat2-host-worktree` | 2 | worktree minus its host glue (restore, cleanup_run, wiring, remove_host, inventory, handoff_person), plus projects/goat_file; W2-ports: `thread_cwd` (`resolve_existing_thread_cwd`, `WorktreeCwdError` from `wiring.rs`); W4 Wave A: the glue's host-free halves (`restore_core`, `cleanup_core`, `inventory_core`, `remove_core`) and `managed_record`, `handoff_receipt` | 24.3k | real (1b, `5c1e337eef4`; W2-ports, `41862c39670`; W4 Wave A) |
| `goat2-host-memory` | 2 | memory (access, bot_notes, extract, model_manager, receipts, watcher) + bot/notes; W2-memA: the glue service, dream, mcp, commands, context, recall, links, peer (reaching `PeerAccess`, `this_hello` and `read_hello` in goat2-host-peer). The dream leader oracle (`HostDreamLeaderOracle`, it reads `control_plane` and `pen_links`) moved to goat2-host-mesh in W2-mesh | 31.1k | real (1c, `43762cd2ba1`; W2-memA, `b82882220d9`) |
| `goat2-host-search` | 2 | search | 8.5k | real (1c, `33063c90ad7`) |
| `goat2-host-gateway` | 2 | gateway primitives + mcp_servers | 8.2k | real (1b, `45c35aa65fb`) |
| `goat2-host-device` | 2 | W2-device: `device/` (simulator and emulator control) | 13.2k | real (W2-device, `b05c0e25fab`) |
| `goat2-host-service` | 2 | W2-service: `service/` (with fixtures), `config`, `update`, `ssh/` and the host-process helpers of server.rs (`get_health`, `status`, `read_host_json`, `HostJsonSnapshots`) | 26.9k | real (W2-service, `941fdda2677`) |
| `goat2-host-cua` | 3 | cua minus desk.rs (-> screen) | 57.3k | real (1c, `2db144b54c7`) |
| `goat2-host-projects` | 3 | projects (-> worktree, assets) | 13.9k | real (1c, `ae18972b82a`) |
| `goat2-host-forge` | 3 | forge (-> worktree, secrets, assets) | 20.3k | real (1c, `6801273f8ad`) |
| `goat2-host-terminal` | 3 | terminal minus ws.rs (-> engines; terminal/ws.rs, the WebSocket glue, and the tests that need a `Host` stay in the facade) | 5.6k | real (1c, `bbbf40ac3de`) |
| `goat2-host-mesh` | 3 | W2-mesh: pen_links, remote_links, phones, control_plane, vcs_refs (minus `reply_for_host`, which takes a `WsHost`; W2-ports moves it), send_trace, `search::PenPeerSearchClient` (from the facade `search/pen_peer.rs`) `memory::dream` (`HostDreamLeaderOracle` next to a re-export of goat2-host-memory's dream engine) and, since P1-12, `pen_supervisor` (it names `pen_node`, so layer 3 is its lowest home). The remote update coordinator and dispatcher that moved here were removed on 2026-12-08 (never configured in production; fleet updates use `fleet_update_apply`). Each keeps its facade path through a shim; `pen_links_integration_tests.rs` (two whole hosts) stays in the facade | 19.7k | real (W2-mesh, `3faadd5074e`) |
| `goat2-host-ports` | 4 | W2-ports: `api` (`WsHost`, `McpHost`, `HtmlRenderArgs`, `HostDiagnosticsArgs`, the whole api.rs), the shared MCP model (`mcp::{keys, key_domains, code_mode, cell_recover, workspace_path, outbound}`, `core::command_receipts` with keys), the code-cell task-local `mcp::code_run::ACTIVE_CODE_CELL_CALL`, `mcp::{invalid, signature}`, the router/host shared parts of the MCP dispatch files (extra_dispatch argument types and decoders, remote_dispatch prechecks, device_dispatch and control_extended `handles`, schedule argument types and validators), `bot::{asks::check, decisions args + InboxError, alerts::AlertsError}`, `core::{plan-mode helpers, mcp_ops::outside_client_for_caller, inbox_feed list types, fork::{history, source}, commands::require_local_thread_for_command}`, `scheduled_tasks` model (records, store, time), `control::{settings, machine, provider}` validators and CLI parsing, `ws::{Tagged, peer::build_peer_host_status, remote_panel frame helpers and validate}`, `terminal::ws`, `forge::ws`, `vcs_refs::reply_for_host`; W2-ws: `checkpoint` (the store-reading glue `serve_diff` / `serve_patch` and their `_in_cwd` forms: the router, the host's peer panel functions and core's tests call it) and `bot::alerts::PAGE_SIZE`. Each old path re-exports; tests that open a whole `Host` (`mcp/keys/mod.rs`, `scheduled_tasks/tests.rs`, ...) stay in the facade. W2-mcp added what the MCP router and the host halves both run: `mcp::failure_classes`, the `control_extended` / `part5_ops` / `device_dispatch` / `docs` / `environment` argument types and shared validators (with the settings schema), and `bot::registry::instructions_fit` | 18.4k | real (W2-ports, `41862c39670`; W2-ws, `f39a4d74c2d`; W2-mcp, `be597e8fb17`) |
| `goat2-host-core` | 5 | W2-core: `core` (`Host`, `Inner` whole, the actor and commands), `bot` (the policy kernel `capabilities`, `registry`, `routing`, `escalation`, `asks`, `models`, `model_policy`, the host-wide feed `attention`, `alerts`, `decisions`, `expiry`, the bot commands `commands` and tool limits `tools`, and the seam `bot::runtime::BotRuntime` with forwarders at the old paths of the modules that moved to goat2-host-bot), `control` (host part), `thread_actions`, `scheduled_tasks` (runner, gate), `grants`, `appearance`, `dev_import`, `lifecycle`, `sandbox`, the host halves of the split files (`mcp::{control_extended, device_dispatch, extra_dispatch, part5_ops}`, `mcp::{host_status, schedule, docs, environment, keys, remote_dispatch}`, `ws::remote_panel`, `remote_update_dispatch::router`, `search`'s host entry points) and every Wave 1 glue file and shim (worktree, projects, cua desk, terminal, gateway, providers, diagnostics, secrets, screen, service tests). It names goat2-host-ports and the crates below it, never goat2-host-ws, -mcp or -cli; `server::version()` readers use `build_info::version()`. Tests that start a server or drive the ws/mcp routers stay in the facade under their old names (`core::card_order_tests`, `cua::desk::tests` (1), `mcp::extra_dispatch::tests` (2, with the host builders in `mcp::extra_dispatch::test_support`), `mcp::tests`, `pen_links::integration_tests`, `auth`, `http_guard`) | 168.3k | real (W2-core, `e152788a075`) |
| `goat2-host-ws` | 6 | W2-ws: `ws` (the UI router and its streams, the phone router, the peer router `ws/peer/` (split by stream into `feeds`, `panel`, `panel_stream`, `thread`, `rpc`, `mux`), the remote thread stream and the router half of `ws/remote_panel`: its panel stream), `phone_pairing`, the frame glue `files::ws` and `search::ws` (with the search tests that use it). At layer 6 it may also use goat2-host-core. The facade keeps `ws.rs` (shim), the five `&Host` panel functions in `ws/remote_panel/mod.rs` (split file) and `tests/ws_host.rs` (the tests that open a whole `Host` or bind the control plane's `MachineDrainRegistry`, with copies of their helpers) | 26.6k | real (W2-ws, `f39a4d74c2d`) |
| `goat2-host-mcp` | 5 | W2-mcp: the agent MCP router: `mcp/mod.rs` (`Service`, `router*`), `describe`, `code_run` (with the router-only task-local `ACTIVE_MCP_PROGRESS`), `circuit_breaker`, `operations` and their tests (`registry_contract` included), and the router halves (`validate` / `prevalidate` / `dispatch` / `is_write_path` / `write_gate_target` / `PART5_PATHS`) of `extra_dispatch`, `part5_ops`, `control_extended` and `device_dispatch`. It reaches the host only through `McpHost`. The host halves (`handle_host`, `authorize_*`, `precheck_write`), `host_status`, `schedule` (scheduler status), `remote_dispatch` and the `keys` shim stay in the facade, each split file re-exporting its router half; the router tests that open a whole `Host` stay there too (`mcp/host_tests.rs`, two in `extra_dispatch.rs`) | 19.1k | real (W2-mcp, `be597e8fb17`) |
| `goat2-host-cli` | 5 | W2-cli: `cli` (the `goat2` CLI) and `connect` (`goat2 connect`), one crate because they name each other. They reach `redact_value` in goat2-host-secrets, the control validators, settings parsing and `ScheduleStore` in goat2-host-ports, `service`, `config`, `update` and the host-process helpers (`get_health`, `status`, `read_host_json`, W2-service) in goat2-host-service, and `pen_node` in goat2-host-peer. `goat2 update check` reads the version from `build_info`, which `bin/goat2.rs` stamps first. Facade shims `src/cli.rs` and `src/connect/mod.rs` | 18.4k | real (W2-cli, `cf97ad28d24`) |
| `goat2-host-media-gen` | 2 | image and video generation and editing for MCP and the WebSocket | new | in place |
| `goat2-host-connectors` | 3 | bot connectors runtime: registry, catalog, approvals, health, Pen proxy pool | new | in place |
| `goat2-host-scheduler` | 6 | scheduled task ticker, dispatch runner, watch settlement, webhook consumer (moved up out of goat2-host-core) | new | in place |
| `goat2-host-slack` | 6 | Slack Socket Mode runtime, bridge and commands (moved up out of goat2-host-core) | new | in place |
| `goat2-host-control-runtime` | 6 | approval gate, machine drain and placement, decommission, provider and settings control handlers, fleet HTTP, REPL (moved up out of goat2-host-core) | new | in place |
| `goat2-host-worktree-runtime` | 6 | storage cleanup runs, person handoff finish, keyed removal, workspace restore (moved up out of goat2-host-core) | new | in place |
| `goat2-host-cloud` | 6 | agents on a provider's cloud (`cloud_agent`): `cloud` (`CloudRuntimeDispatch`, repository preflight cache, session book, address checks, redaction) and one file per provider in `drivers`. goat2-host-core reaches it only through `CloudRuntimePort` in goat2-host-ports, which the facade installs on `HostOptions::cloud_runtime` | new | in place |
| `goat2-host-bot` | 6 | Wave B S3 (docs/design/adr-host-core-upward-mcp-bot-split.md): the bot services above host-core: `bot::{brief, guards, receipt_lang, waits, waits_ssrf, pool, pool_brain, pool_sync, pool_view, work_ledger, watchdog, proposals, mcp, chat_tabs}` and the turn hooks, behind `BotService` (implements host-core's `BotRuntime`; the facade installs it through `HostOptions.bot_runtime`). `goat2_host::bot` re-exports this crate's `bot`, which re-exports host-core's kernel modules at their old paths | 14.6k | real (Wave B S3) |
| `goat2-host-mcp-dispatch` | 7 | the MCP effects, moved up out of goat2-host-core (`docs/design/adr-host-core-upward-mcp-bot-split.md`, slices S1 and S2): `core::mcp_ops` (`impl McpHost`, on `McpSurface(Host)` because of the orphan rule) and the host halves `mcp::{artifacts, control_extended, device_dispatch, docs, environment, extra_dispatch, host_status, part5_ops, ssh_connect}`, with the tests that call `McpHost` on a whole `Host`. Since P1-12 also the caller side of `mcp::remote_dispatch` (`thread.launch`, `task.create`, `origin.report`, `thread.unwatch`, artifact pull and push, and send, wait, stop, interrupt, organize, resend and read on another machine); since 2026-12-27 also its owner side, which answers an authenticated peer's RPC here (`peer_entry`, `peer_dispatch`, `peer_auth`, `peer_launch`, `peer_send`, `peer_thread_ops`, `peer_ui_owner`, `decisions_owner`, `deliver_report`, `board_rpc`, the artifact session owner, and both sides of the remote queue, surface and diagnostics calls). The dispatch state, the completion watchers and the calls the UI makes to other machines stay in host-core. Host-core reaches it only through `PeerToolSurface` (`core/peer_tools.rs`: `tools` and `peer_rpc`), which the facade installs (`McpDispatch`). Layer 7 leaves layer 6 for `goat2-host-bot` (slice S4) | 26k | real (S1/S2) |
| `goat2-host` | 8 | facade and composition root: `server` (listener, version stamps, `start*`), `pen_service`, `logging`, 3 bins, `tests/`; `lib.rs` is one line per module (`pub use goat2_host_core::<m>;`, or a local module holding a router half and a host half, or keeping facade tests: `mcp`, `ws`, `search`, `cua`, `core`, `auth`, `http_guard`, `pen_links`, `cli`, `connect`, `phone_pairing`) | src 7.5k (2026-12-22) | real (W2-core, `e152788a075`) |

Wave 2 (design and lane table in `docs/lanes/PART_HOT_W2.md`) added L1 `goat2-host-mcp-catalog`, L2 `goat2-host-device` and `goat2-host-service`, L3 `goat2-host-mesh`, L4 `goat2-host-ports` (`WsHost`, `McpHost` and the types they name), L5 `goat2-host-core` / `-ws` / `-mcp` / `-cli` and left `goat2-host` (server, Pen service, bins, tests) on top. All of them have landed; `-ws` has since moved to L6 and `-core` depends on `-mcp`.

## Rules

- Folders stay flat: `crates/goat2-host-<module>`, folder name = crate name, root `members = ["crates/*"]`, every internal path and external version in root `[workspace.dependencies]`. The 16 existing crates do not move.
- Each crate declares `[package.metadata.goat2] layer = N`. A crate depends (normal, build or dev) only on lower layers; a same-layer dependency must be listed in `same_layer_deps`. `scripts/check-layers.py` (run by `pnpm check:ratchets`) enforces it, plus two ratchets: `crates/goat2-host/src` line count only goes down, and no crate without a layer.
- The crates that existed before the split are layer 0 (below every host crate) and list their layer-0 dependencies in `same_layer_deps`, except `goat2-host` (8) and `goat2-parity` (9, above the facade it drives over the wire). Layers 6 and 7 hold the crates above goat2-host-core (`goat2-host-mcp-dispatch` at 7). The client and Pen crates use the same numbers: `goat2-client-ffi` 1, `goat2-phone`, `goat2-pen-net`, `-discovery` and `-store` 2, `goat2-pen-node` and `-relay` 3, `goat2-pen-cli` 4, the rest 0.
- A moved module's shim in the facade takes the other module-path form, so every moved file is a pure git rename and open lanes' edits follow it: a file module `util.rs` leaves `src/util/mod.rs` (`pub use goat2_host_kit::util::*;`), a folder module `auth/` leaves `src/auth.rs`. Tests that need the facade (a whole `Host`, `server::start`, `logging`, `diagnostics`) stay in that shim file.
- `goat2-usage` depends on `serde` and `serde_json` and on nothing else, optional dependencies included, because OpenCodex imports the folder as it is. Code that reads a clock, a file, a process or the network stays in the engine crate and passes text, JSON, the time and the provider instance id in. ts-rs and schemars derives for its types come from `goat2_contracts::usage_schema`, which compiles `crates/goat2-usage/src/usage.rs` a second time with `goat2_contract_schema` set. A contract field of such a type names the schema type with `ts(as = ..)` and `schemars(with = ..)`.
- New behaviour goes into a feature crate; the facade only wires. Feature crates expose non-generic interfaces (`&dyn`, `Arc<dyn>`).
- Paths `goat2_host::<module>::...` keep working: each moved module's `mod.rs` in the facade re-exports the new crate.
- Version stamps (`GOAT2_BUILD_VERSION/COMMIT`, `CARGO_PKG_VERSION` uses) stay in the facade so low crates do not rebuild every commit. Crates below the facade read the version from `goat2_host_kit::build_info::version()`, which the facade stamps with `server::version()` in every entry point (`main`, `server::start*`, and `bin/goat2.rs`, which includes `version.rs` without linking the facade library); it is "0.0.0" until then.
- `goat2-memory` default features are empty; only `goat2-host` turns on `semantic-onnx`.
- A change in a `goat2-host-*` crate also runs the crates that depend on it, `goat2-host` and parity included, when the full selection runs (`scripts/ci-select-rust-crates.py`); pull request shards test the touched crates only.
