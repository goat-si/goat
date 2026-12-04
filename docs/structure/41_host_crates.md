# 41 Host crates (planned split of goat2-host)

State: **in progress**. Owner decision 2026-12-03 evening; plan and lane rules in `docs/lanes/PART_HOT.md` (Fable 5.2 review of `a9bed88c6ae` + public research). As of `origin/goat2` `bc8d8e16063` (2026-12-04) 22 crates are real (Waves 0a, 0b, 1a, 1b, 1c; `crates/goat2-host/src` down to 310,692 lines) and the nine Wave 2 crates exist only as empty placeholders (W2-0, `b584cdc8b90`). Each row flips to `real` with its merge SHA when that crate lands; until then the code still lives in `crates/goat2-host/src/<module>` and `40_deps.md` describes the real graph. Wave 2 (core, ws, mcp, cli and the crates between them) is designed in `docs/lanes/PART_HOT_W2.md`.

## Why

`goat2-host` is about 610k lines (src 527k in 445 files, tests 85k). Any host change rebuilds and retests all of it, host merge gates took 10-20 minutes, and lanes collide in the same files. Splitting the leaves out means a feature lane builds and tests only its own crate plus the facade.

## Layers

```mermaid
flowchart BT
  subgraph L1["L1 base"]
    kit["goat2-host-kit"]
    hapi["goat2-host-api (types only)"]
    peer["goat2-host-peer"]
    hstore["goat2-host-store"]
    testkit["goat2-host-testkit (dev only)"]
  end
  subgraph L2["L2 features"]
    secrets["-secrets"]; checkpoint["-checkpoint"]; skills["-skills"]; channels["-channels"]
    speech["-speech"]; diag["-diagnostics"]; screen["-screen"]; assets["-assets"]
    engines["-engines"]; worktree["-worktree"]; memory["-memory"]; search["-search"]; gateway["-gateway"]
  end
  subgraph L3["L3 features on features"]
    cua["-cua"]; projects["-projects"]; forge["-forge"]; terminal["-terminal"]
  end
  facade["L6 goat2-host (facade: core, mcp, ws, cli, bot, control, server, bins, tests)"]
  L2 --> L1
  cua --> screen
  projects --> worktree
  projects --> assets
  forge --> worktree
  forge --> secrets
  forge --> assets
  terminal --> engines
  facade --> L3
  facade --> L2
  facade --> L1
```

| Crate | Layer | Holds (from `goat2-host/src`) | Approx. lines | State |
|---|---|---|---|---|
| `goat2-host-kit` | 1 | util, stall, pressure, http_guard + auth, settings, keep_awake, staging (`make_staging_private`, from server.rs); W2-boot: `build_info` (runtime build stamp, set by the facade's entry points) and `net` (`bind_exclusive`, `PortGuard`, `bound_send_buffer` from server.rs and ws/mod.rs) | 7.0k | real (0a, `1cfc19032f8`; W2-boot) |
| `goat2-host-testkit` | 1 (dev) | private_tempdir, test_self_exe | small | real (0a, `1cfc19032f8`) |
| `goat2-host-api` | 1 | data types of api/commands, envelope, memory_search, Args/enums of api.rs, plus `AppImage` (from screen/app_port.rs; `SurfaceResult` holds it). `WsHost`, `McpHost`, `HtmlRenderArgs` (html_render limits) and `HostDiagnosticsArgs` (diagnostics log level) moved to goat2-host-ports in W2-ports, whose `api` module re-exports this crate beside them | 2.1k | real (0b, `d70b631b4fc`) |
| `goat2-host-peer` | 1 | ws/peer.rs protocol types and constants, OverflowTrigger, PeerRpc*, PeerDialer; W2-boot: `access` (`PeerAccess`, the peer gate, with its `DrainSource` port that `MachineDrainRegistry` implements), `hello` (`this_hello` and the remote_links hello check), `pen` (`SERVICE`, `pen_channel`, `pen_node` from pen_service.rs) | 1.7k | real (0b, `c36d2fcacdd`; W2-boot) |
| `goat2-host-store` | 1 | store/mod.rs (ThreadStore, LaneAStore) | 1.1k | real (0b, `5b43a4bb28c`) |
| `goat2-host-secrets` | 2 | secrets; W2-ports: `redact` is a module (the shared ruleset re-exported, plus `redact_value` and the sorted walkers from `control/mod.rs`) | 11.1k | real (1a, `b9f6d8bd22a`; W2-ports) |
| `goat2-host-checkpoint` | 2 | checkpoint | 8.5k | real (1a, `513b52078b8`) |
| `goat2-host-skills` | 2 | skills | 5.5k | real (1a, `d0e04217424`) |
| `goat2-host-channels` | 2 | channels | 10.8k | real (1a, `f3edaeec3c8`) |
| `goat2-host-speech` | 2 | speech | 5.6k | real (1a, `744bd3c00cf`) |
| `goat2-host-diagnostics` | 2 | diagnostics | 4.7k | real (1a, `2eb4e04a5be`) |
| `goat2-host-screen` | 2 | screen + cursor | 26.9k | real (1c, `85a43493ae1`) |
| `goat2-host-assets` | 2 | assets + files + html_render (one cycle) | 19.3k | real (1c, `8a105da82e6`) |
| `goat2-host-diagnostics` | 2 | diagnostics, and `HostDiagnostics` (W2-boot; its snapshot reads `build_info`) | 5.3k | real (1a, `2eb4e04a5be`; W2-boot) |
| `goat2-host-screen` | 2 | screen + cursor | 26k | planned (1c, in flight) |
| `goat2-host-assets` | 2 | assets + files + html_render (one cycle) | 19k | planned (1c, in flight) |
| `goat2-host-engines` | 2 | engine (mod, sdk, claude, codex, fake), providers/settings, providers/usage_ledger. `providers/mod.rs` and `engine/acp.rs` (about 8k, `&Host`) stay in the facade until Wave 2 W2-engines | 16.2k | real (1b, `82ec6da6158`) |
| `goat2-host-engines` | 2 | engine (mod, sdk, claude, codex, fake, acp), providers (mod, settings, usage_ledger, workspace), `SigninLink` and the `ProvidersHost` port (W2-engines: `Providers` takes `&dyn ProvidersHost`, `Host` implements it in `core/providers_host.rs`; Host-building providers tests stay in the facade's `providers/host_tests.rs`); same-layer dependency on goat2-host-skills | 22k | real (1b, `82ec6da6158`; W2-engines) |
| `goat2-host-engines` | 2 | engine (mod, sdk, claude, codex, fake), providers/settings, providers/usage_ledger. `providers/mod.rs` and `engine/acp.rs` (about 8k, `&Host`) stay in the facade until Wave 2 W2-engines | 16.2k | real (1b, `82ec6da6158`) |
| `goat2-host-worktree` | 2 | worktree minus 5 glue files (restore, cleanup_run, wiring, remove_host, inventory), plus projects/goat_file; W2-ports: `thread_cwd` (`resolve_existing_thread_cwd`, `WorktreeCwdError` from `wiring.rs`) | 18.1k | real (1b, `5c1e337eef4`; W2-ports) |
| `goat2-host-memory` | 2 | memory (access, bot_notes, extract, model_manager, receipts, watcher) + bot/notes; W2-memA: the glue service, dream, mcp, commands, context, recall, links, peer (reaching `PeerAccess`, `this_hello` and `read_hello` in goat2-host-peer). The dream leader oracle (`HostDreamLeaderOracle`, it reads `control_plane` and `pen_links`) moved to goat2-host-mesh in W2-mesh | 30.4k | real (1c, `43762cd2ba1`; W2-memA) |
| `goat2-host-mesh` | 3 | W2-mesh: pen_links, remote_links, remote_update, remote_update_dispatch (minus `router`, which takes a `Host`), phones, control_plane, vcs_refs (minus `reply_for_host`, which takes a `WsHost`; W2-ports moves it), send_trace, `search::PenPeerSearchClient` (from the facade `search/pen_peer.rs`) and `memory::dream` (`HostDreamLeaderOracle` next to a re-export of goat2-host-memory's dream engine). Each keeps its facade path through a shim; `pen_links_integration_tests.rs` (two whole hosts) stays in the facade | 18.1k | real (W2-mesh, `goat2_hot_w2_mesh`) |
| `goat2-host-ports` | 4 | W2-ports: `api` (`WsHost`, `McpHost`, `HtmlRenderArgs`, `HostDiagnosticsArgs`, the whole api.rs), the shared MCP model (`mcp::{keys, key_domains, code_mode, cell_recover, workspace_path, outbound}`, `core::command_receipts` with keys), the code-cell task-local `mcp::code_run::ACTIVE_CODE_CELL_CALL`, `mcp::{invalid, signature}`, the router/host shared parts of the MCP dispatch files (extra_dispatch argument types and decoders, remote_dispatch prechecks, device_dispatch and control_extended `handles`, schedule argument types and validators), `bot::{asks::check, decisions args + InboxError, alerts::AlertsError}`, `core::{plan-mode helpers, mcp_ops::outside_client_for_caller, inbox_feed list types, fork::{history, source}, commands::require_local_thread_for_command}`, `scheduled_tasks` model (records, store, time), `control::{settings, machine, provider}` validators and CLI parsing, `ws::{Tagged, peer::build_peer_host_status, remote_panel frame helpers and validate}`, `terminal::ws`, `forge::ws`, `vcs_refs::reply_for_host`. Each old path re-exports; tests that open a whole `Host` (`mcp/keys/mod.rs`, `scheduled_tasks/tests.rs`, ...) stay in the facade | 16.0k | real (W2-ports, `goat2_hot_w2_ports`) |
| `goat2-host-worktree` | 2 | worktree minus 5 glue files (restore, cleanup_run, wiring, remove_host, inventory), plus projects/goat_file | 18.1k | real (1b, `5c1e337eef4`) |
| `goat2-host-memory` | 2 | memory (access, bot_notes, extract, model_manager, receipts, watcher) + bot/notes; W2-memA: the glue service, dream, mcp, commands, context, recall, links, peer (reaching `PeerAccess`, `this_hello` and `read_hello` in goat2-host-peer). The dream leader oracle (`HostDreamLeaderOracle`, it reads `control_plane` and `pen_links`) moved to goat2-host-mesh in W2-mesh | 30.4k | real (1c, `43762cd2ba1`; W2-memA) |
| `goat2-host-mesh` | 3 | W2-mesh: pen_links, remote_links, remote_update, remote_update_dispatch (minus `router`, which takes a `Host`), phones, control_plane, vcs_refs (minus `reply_for_host`, which takes a `WsHost`; W2-ports moves it), send_trace, `search::PenPeerSearchClient` (from the facade `search/pen_peer.rs`) and `memory::dream` (`HostDreamLeaderOracle` next to a re-export of goat2-host-memory's dream engine). Each keeps its facade path through a shim; `pen_links_integration_tests.rs` (two whole hosts) stays in the facade | 18.1k | real (W2-mesh, `goat2_hot_w2_mesh`) |
| `goat2-host-cli` | 5 | W2-cli: `cli` (the `goat2` CLI) and `connect` (`goat2 connect`), one crate because they name each other. They reach `redact_value` in goat2-host-secrets, the control validators, settings parsing and `ScheduleStore` in goat2-host-ports, `service`, `config`, `update` and the host-process helpers (`get_health`, `status`, `read_host_json`, W2-service) in goat2-host-service, and `pen_node` in goat2-host-peer. `goat2 update check` reads the version from `build_info`, which `server::run_cli` stamps first. Facade shims `src/cli.rs` and `src/connect/mod.rs` | 18.2k | real (W2-cli, `goat2_hot_w2_cli`) |
| `goat2-host-ports` | 4 | W2-ports: `api` (`WsHost`, `McpHost`, `HtmlRenderArgs`, `HostDiagnosticsArgs`, the whole api.rs), the shared MCP model (`mcp::{keys, key_domains, code_mode, cell_recover, workspace_path, outbound}`, `core::command_receipts` with keys), the code-cell task-local `mcp::code_run::ACTIVE_CODE_CELL_CALL`, `mcp::{invalid, signature}`, the router/host shared parts of the MCP dispatch files (extra_dispatch argument types and decoders, remote_dispatch prechecks, device_dispatch and control_extended `handles`, schedule argument types and validators), `bot::{asks::check, decisions args + InboxError, alerts::AlertsError}`, `core::{plan-mode helpers, mcp_ops::outside_client_for_caller, inbox_feed list types, fork::{history, source}, commands::require_local_thread_for_command}`, `scheduled_tasks` model (records, store, time), `control::{settings, machine, provider}` validators and CLI parsing, `ws::{Tagged, peer::build_peer_host_status, remote_panel frame helpers and validate}`, `terminal::ws`, `forge::ws`, `vcs_refs::reply_for_host`; W2-ws: `checkpoint` (the store-reading glue `serve_diff` / `serve_patch` and their `_in_cwd` forms: the router, the host's peer panel functions and core's tests call it) and `bot::alerts::PAGE_SIZE`. Each old path re-exports; tests that open a whole `Host` (`mcp/keys/mod.rs`, `scheduled_tasks/tests.rs`, ...) stay in the facade | 16.1k | real (W2-ports, `goat2_hot_w2_ports`; W2-ws) |
| `goat2-host-ws` | 5 | W2-ws: `ws` (the UI router and its streams, the phone router, the peer router `ws/peer.rs`, the remote thread stream and the router half of `ws/remote_panel`: its panel stream), `phone_pairing`, the frame glue `files::ws` and `search::ws` (with the search tests that use it). It reaches the host only through `WsHost`. The facade keeps `ws.rs` (shim), the five `&Host` panel functions in `ws/remote_panel/mod.rs` (split file) and `ws/host_tests.rs` (declared as `ws::tests`: the tests that open a whole `Host`, use `server::require_open_files` or bind the control plane's `MachineDrainRegistry`, with copies of their helpers) | 22.4k | real (W2-ws, `goat2_hot_w2_ws`) |
| `goat2-host-ports` | 4 | W2-ports: `api` (`WsHost`, `McpHost`, `HtmlRenderArgs`, `HostDiagnosticsArgs`, the whole api.rs), the shared MCP model (`mcp::{keys, key_domains, code_mode, cell_recover, workspace_path, outbound}`, `core::command_receipts` with keys), the code-cell task-local `mcp::code_run::ACTIVE_CODE_CELL_CALL`, `mcp::{invalid, signature}`, the router/host shared parts of the MCP dispatch files (extra_dispatch argument types and decoders, remote_dispatch prechecks, device_dispatch and control_extended `handles`, schedule argument types and validators), `bot::{asks::check, decisions args + InboxError, alerts::AlertsError}`, `core::{plan-mode helpers, mcp_ops::outside_client_for_caller, inbox_feed list types, fork::{history, source}, commands::require_local_thread_for_command}`, `scheduled_tasks` model (records, store, time), `control::{settings, machine, provider}` validators and CLI parsing, `ws::{Tagged, peer::build_peer_host_status, remote_panel frame helpers and validate}`, `terminal::ws`, `forge::ws`, `vcs_refs::reply_for_host`. Each old path re-exports; tests that open a whole `Host` (`mcp/keys/mod.rs`, `scheduled_tasks/tests.rs`, ...) stay in the facade. W2-mcp added what the MCP router and the host halves both run: `mcp::failure_classes`, the `control_extended` / `part5_ops` / `device_dispatch` / `docs` / `environment` argument types and shared validators (with the settings schema), and `bot::registry::instructions_fit` | 17.4k | real (W2-ports, `goat2_hot_w2_ports`; W2-mcp) |
| `goat2-host-mcp` | 5 | W2-mcp: the agent MCP router: `mcp/mod.rs` (`Service`, `router*`), `describe`, `code_run` (with the router-only task-local `ACTIVE_MCP_PROGRESS`), `circuit_breaker`, `operations` and their tests (`registry_contract` included), and the router halves (`validate` / `prevalidate` / `dispatch` / `is_write_path` / `write_gate_target` / `PART5_PATHS`) of `extra_dispatch`, `part5_ops`, `control_extended` and `device_dispatch`. It reaches the host only through `McpHost`. The host halves (`handle_host`, `authorize_*`, `precheck_write`), `host_status`, `schedule` (scheduler status), `remote_dispatch` and the `keys` shim stay in the facade, each split file re-exporting its router half; the router tests that open a whole `Host` stay there too (`mcp/host_tests.rs`, two in `extra_dispatch.rs`) | 18.8k | real (W2-mcp, `goat2_hot_w2_mcp`) |
| `goat2-host-worktree` | 2 | worktree minus 5 glue files (restore, cleanup_run, wiring, remove_host, inventory), plus projects/goat_file | 18.1k | real (1b, `5c1e337eef4`) |
| `goat2-host-memory` | 2 | memory (access, bot_notes, extract, model_manager, receipts, watcher) + bot/notes; W2-memA: the glue service, dream, mcp, commands, context, recall, links, peer (reaching `PeerAccess`, `this_hello` and `read_hello` in goat2-host-peer). The dream leader oracle (`HostDreamLeaderOracle`, it reads `control_plane` and `pen_links`) moved to goat2-host-mesh in W2-mesh | 30.4k | real (1c, `43762cd2ba1`; W2-memA) |
| `goat2-host-mesh` | 3 | W2-mesh: pen_links, remote_links, remote_update, remote_update_dispatch (minus `router`, which takes a `Host`), phones, control_plane, vcs_refs (minus `reply_for_host`, which takes a `WsHost`; W2-ports moves it), send_trace, `search::PenPeerSearchClient` (from the facade `search/pen_peer.rs`) and `memory::dream` (`HostDreamLeaderOracle` next to a re-export of goat2-host-memory's dream engine). Each keeps its facade path through a shim; `pen_links_integration_tests.rs` (two whole hosts) stays in the facade | 18.1k | real (W2-mesh, `goat2_hot_w2_mesh`) |
| `goat2-host-search` | 2 | search | 7.7k | real (1c, `33063c90ad7`) |
| `goat2-host-gateway` | 2 | gateway primitives + mcp_servers | 8.2k | real (1b, `45c35aa65fb`) |
| `goat2-host-cua` | 3 | cua minus desk.rs (-> screen) | 49k | real (1c, `2db144b54c7`) |
| `goat2-host-projects` | 3 | projects (-> worktree, assets) | 11.5k | real (1c, `ae18972b82a`) |
| `goat2-host-forge` | 3 | forge (-> worktree, secrets, assets) | 13k | real (1c, `6801273f8ad`) |
| `goat2-host` | 6 | facade: core, mcp, ws, cli, bot, control, thread_actions, scheduled_tasks, pen_*, service, server, glue files, 3 bins, `tests/` | src 454k at `513b52078b8`, about 277k after Wave 1c (minus the 177k of the 1c modules) | real |
| `goat2-host-terminal` | 3 | terminal minus ws.rs (-> engines; terminal/ws.rs, the WebSocket glue, and the tests that need a `Host` stay in the facade) | 5.4k | real (1c, `goat2_hot_1c_terminal`) |
| `goat2-host` | 6 | facade: core, mcp, ws, cli, bot, control, thread_actions, scheduled_tasks, pen_*, service, server, glue files, 3 bins, `tests/` | about 270k after the split | real |

Wave 2 (design in `docs/lanes/PART_HOT_W2.md`): L1 `goat2-host-mcp-catalog`, L2 `goat2-host-device` and `goat2-host-service`, L3 `goat2-host-mesh`, L4 `goat2-host-ports` (`WsHost`, `McpHost` and the types they name), L5 `goat2-host-core` / `-ws` / `-mcp` / `-cli` (independent of each other), L6 `goat2-host` (server, Pen service, bins, tests).

## Rules

- Folders stay flat: `crates/goat2-host-<module>`, folder name = crate name, root `members = ["crates/*"]`, every internal path and external version in root `[workspace.dependencies]`. The 16 existing crates do not move.
- Each crate declares `[package.metadata.goat2] layer = N`. A crate depends (normal, build or dev) only on lower layers; a same-layer dependency must be listed in `same_layer_deps`. `scripts/check-layers.py` (run by `pnpm check:ratchets`) enforces it, plus two ratchets: `crates/goat2-host/src` line count only goes down, and no crate without a layer.
- The crates that existed before the split are layer 0 (below every host crate) and list their layer-0 dependencies in `same_layer_deps`, except `goat2-host` (6) and `goat2-parity` (7, above the facade it drives over the wire).
- A moved module's shim in the facade takes the other module-path form, so every moved file is a pure git rename and open lanes' edits follow it: a file module `util.rs` leaves `src/util/mod.rs` (`pub use goat2_host_kit::util::*;`), a folder module `auth/` leaves `src/auth.rs`. Tests that need the facade (a whole `Host`, `server::start`, `logging`, `diagnostics`) stay in that shim file.
- New behaviour goes into a feature crate; the facade only wires. Feature crates expose non-generic interfaces (`&dyn`, `Arc<dyn>`).
- Paths `goat2_host::<module>::...` keep working: each moved module's `mod.rs` in the facade re-exports the new crate. Nobody edits `crates/goat2-host/src/lib.rs` during the split.
- Version stamps (`GOAT2_BUILD_VERSION/COMMIT`, `CARGO_PKG_VERSION` uses) stay in the facade so low crates do not rebuild every commit. Crates below the facade read the version from `goat2_host_kit::build_info::version()`, which the facade stamps with `server::version()` in every entry point (`main`, `server::start*`, `server::run_cli`); it is "0.0.0" until then.
- `goat2-memory` default features are empty; only `goat2-host` turns on `semantic-onnx`.
- A change in a `goat2-host-*` crate also runs the `goat2-host` and parity gates until Wave 2 is done.
