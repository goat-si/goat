# 41 Host crates (planned split of goat2-host)

State: **planned**. Owner decision 2026-12-03 evening; plan and lane rules in `docs/lanes/PART_HOT.md` (Fable 5.2 review of `a9bed88c6ae` + public research). Wave 0a starts 2026-12-03 22:00 KST. Each row flips to `real` with its merge SHA when that crate lands. Until then the code still lives in `crates/goat2-host/src/<module>` and `40_deps.md` describes the real graph.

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
  terminal --> worktree
  terminal --> engines
  facade --> L3
  facade --> L2
  facade --> L1
```

| Crate | Layer | Holds (from `goat2-host/src`) | Approx. lines | State |
|---|---|---|---|---|
| `goat2-host-kit` | 1 | util, stall, pressure, http_guard + auth, settings, keep_awake, staging (`make_staging_private`, from server.rs) | 6.7k | real (0a, `goat2_hot_w0a`) |
| `goat2-host-testkit` | 1 (dev) | private_tempdir, test_self_exe | small | real (0a, `goat2_hot_w0a`) |
| `goat2-host-api` | 1 | data types of api/commands, envelope, memory_search, Args/enums of api.rs, plus `AppImage` (from screen/app_port.rs; `SurfaceResult` holds it). `WsHost`, `McpHost`, `HtmlRenderArgs` (html_render limits) and `HostDiagnosticsArgs` (diagnostics log level) stay in the facade | 2.1k | real (0b, `goat2_hot_0b_api`) |
| `goat2-host-peer` | 1 | ws/peer.rs protocol types and constants, OverflowTrigger, PeerRpc*, PeerDialer | - | planned (0b) |
| `goat2-host-store` | 1 | store/mod.rs (ThreadStore, LaneAStore) | - | planned (0b) |
| `goat2-host-secrets` | 2 | secrets | 11k | planned (1a) |
| `goat2-host-checkpoint` | 2 | checkpoint | 8.5k | planned (1a) |
| `goat2-host-skills` | 2 | skills | 5.5k | planned (1a) |
| `goat2-host-channels` | 2 | channels | 10.8k | planned (1a) |
| `goat2-host-speech` | 2 | speech | 5.6k | planned (1a) |
| `goat2-host-diagnostics` | 2 | diagnostics | 5.3k | planned (1a) |
| `goat2-host-screen` | 2 | screen + cursor | 26k | planned (1b) |
| `goat2-host-assets` | 2 | assets + files + html_render (one cycle) | 19k | planned (1b) |
| `goat2-host-engines` | 2 | engine + providers (one cycle) | 19k | planned (1b) |
| `goat2-host-worktree` | 2 | worktree minus 5 glue files, plus projects/goat_file | 12k | planned (1b) |
| `goat2-host-memory` | 2 | memory + bot/notes (dream.rs stays in the facade) | - | planned (1b) |
| `goat2-host-search` | 2 | search | - | planned (1b) |
| `goat2-host-gateway` | 2 | gateway + mcp_servers | - | planned (1b) |
| `goat2-host-cua` | 3 | cua minus desk.rs (-> screen) | 42k | planned (1c) |
| `goat2-host-projects` | 3 | projects (-> worktree, assets) | - | planned (1c) |
| `goat2-host-forge` | 3 | forge (-> worktree, secrets, assets) | - | planned (1c) |
| `goat2-host-terminal` | 3 | terminal (-> worktree, engines) | - | planned (1c) |
| `goat2-host` | 6 | facade: core, mcp, ws, cli, bot, control, thread_actions, scheduled_tasks, pen_*, service, server, glue files, 3 bins, `tests/` | about 270k after the split | real |

Later (next session, after a design review): L4 `goat2-host-ports` (`WsHost`, `McpHost`) -> L5 `goat2-host-core` / `-ws` / `-mcp` / `-cli` / `-service` -> L6 bin.

## Rules

- Folders stay flat: `crates/goat2-host-<module>`, folder name = crate name, root `members = ["crates/*"]`, every internal path and external version in root `[workspace.dependencies]`. The 16 existing crates do not move.
- Each crate declares `[package.metadata.goat2] layer = N`. A crate depends (normal, build or dev) only on lower layers; a same-layer dependency must be listed in `same_layer_deps`. `scripts/check-layers.py` (run by `pnpm check:ratchets`) enforces it, plus two ratchets: `crates/goat2-host/src` line count only goes down, and no crate without a layer.
- The crates that existed before the split are layer 0 (below every host crate) and list their layer-0 dependencies in `same_layer_deps`, except `goat2-host` (6) and `goat2-parity` (7, above the facade it drives over the wire).
- A moved module's shim in the facade takes the other module-path form, so every moved file is a pure git rename and open lanes' edits follow it: a file module `util.rs` leaves `src/util/mod.rs` (`pub use goat2_host_kit::util::*;`), a folder module `auth/` leaves `src/auth.rs`. Tests that need the facade (a whole `Host`, `server::start`, `logging`, `diagnostics`) stay in that shim file.
- New behaviour goes into a feature crate; the facade only wires. Feature crates expose non-generic interfaces (`&dyn`, `Arc<dyn>`).
- Paths `goat2_host::<module>::...` keep working: each moved module's `mod.rs` in the facade re-exports the new crate. Nobody edits `crates/goat2-host/src/lib.rs` during the split.
- Version stamps (`GOAT2_BUILD_VERSION/COMMIT`, `CARGO_PKG_VERSION` uses) stay in the facade so low crates do not rebuild every commit.
- `goat2-memory` default features are empty; only `goat2-host` turns on `semantic-onnx`.
- A change in a `goat2-host-*` crate also runs the `goat2-host` and parity gates until Wave 2 is done.
