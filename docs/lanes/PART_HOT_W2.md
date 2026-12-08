# PART HOT Wave 2 · core, ws, mcp, cli and the ports between them

Owner decision 2026-12-03 ("전부 다 하라"): after Wave 1 moves the feature modules out, split what is left of the
`goat2-host` facade so that a change in core, the WebSocket API, the agent MCP surface or the CLI rebuilds and retests
only its own crate. This file is the design and the lane briefs; `docs/lanes/PART_HOT.md` stays the rulebook (flat
folders, layers, slot rules, shims, gates). Every Wave 2 lane reads `AGENTS.md`, `docs/lanes/PART1.md`,
`docs/lanes/PART_HOT.md` and this file. Design reviewed by Claude Fable 5.2 (read-only; round 1 CHANGES with 2 P0 and 7 P1, round 2 CHANGES with
5 P1; all folded in below).

State: **done**. All 13 Wave 2 lanes landed on `origin/goat2`; W2-core `e152788a075` was the last, and the facade's
`crates/goat2-host/src` is down to 17,291 lines. The Landed column of §4.1 and §4.2 has each lane's squash SHA. The
numbers below are design-time measurements.

Base of every number below: `origin/goat2` `513b52078b8` (2026-12-04 02:27 KST). At that commit Wave 0a, 0b, 1a and 1b
have landed (14 crates, `docs/structure/41_host_crates.md`) and **Wave 1c has not**: assets, files, html_render, screen,
cursor, memory, search, cua, projects, forge and terminal still live in `crates/goat2-host/src` (8 lanes are moving
them). Paths below are relative to `crates/goat2-host/src/` unless they start with `crates/`, `docs/` or `scripts/`.

## 1. Measured shape

Counts come from [PART_HOT_W2_graph.py](PART_HOT_W2_graph.py) (python3, stdlib only, run from the repo root). It drops
`#[cfg(test)]` items and test files, then counts `crate::<module>` paths, plain and grouped. It is lexical: no `super::`
or alias resolution, and `syms` does not expand grouped imports, so counts are a lower bound (§1.4 lists what it missed).

```sh
python3 docs/lanes/PART_HOT_W2_graph.py summary            # lines, test lines, files naming Host, SCCs
python3 docs/lanes/PART_HOT_W2_graph.py edges ws,mcp,cli    # who a module calls and who calls it
python3 docs/lanes/PART_HOT_W2_graph.py syms 'mcp>core'     # the crate::core::... paths mcp names
python3 docs/lanes/PART_HOT_W2_graph.py host mcp            # non-test files that name Host
```

### 1.1 Lines (src only)

| Module | Lines (tests included) | Non-test | Non-test files naming `Host` |
|---|---|---|---|
| facade total | 454,154 | 290,969 | |
| core | 58,611 | 40,755 | 14 |
| mcp | 52,584 | 32,266 | 10 (22.4k non-test lines in them) |
| ws | 23,458 | 10,296 | 1 (`ws/remote_panel/mod.rs`) |
| service | 16,212 | 10,533 | 0 |
| cli | 14,528 | 10,725 | 0 |
| bot | 10,498 | 7,282 | 13 |
| device | 10,381 | 8,223 | 0 |
| control | 7,149 | 4,001 | 6 |
| scheduled_tasks / thread_actions | 6,653 / 6,611 | 5,147 / 4,495 | 2 / 3 |
| providers + engine/acp (1b residue) | 5,265 + 2,729 | 2,902 + 1,880 | 1 / 0 |
| mesh modules (pen_links, remote_links, remote_update(_dispatch), phones, phone_pairing, control_plane, vcs_refs, send_trace) | 18,250 | 12,044 | 1 (`remote_update_dispatch.rs`) |
| Wave 1c modules (11) | 177,010 | 111,852 | |

After Wave 1c the facade holds about 180k non-test lines (290,969 - 111,852, plus whatever glue the 1c lanes leave).

### 1.2 Cycles

Strongly connected components over modules, non-test code only:

- now: one SCC of **49** modules plus `cli <-> connect`;
- with the Wave 1c modules removed: one SCC of **38** modules (api, appearance, bot, checkpoint, config, control,
  control_plane, core, dev_import, device, diagnostics, engine, gateway, grants, http_guard, lifecycle, logging, mcp,
  pen_links, pen_service, pen_supervisor, phone_pairing, phones, providers, remote_links, remote_update,
  remote_update_dispatch, scheduled_tasks, secrets, send_trace, server, service, ssh, thread_actions, update, vcs_refs,
  worktree, ws) plus `cli <-> connect`.

checkpoint, diagnostics, gateway, secrets and worktree are in it only through the glue files Wave 1 left in the facade on
purpose; device only through the kit shims it names.

### 1.3 What already points the right way

`WsHost` (`api.rs:23`, 70 methods) is implemented by `Host` in `core/commands.rs:7863`, and the UI router takes
`Arc<dyn WsHost>` (`ws/mod.rs:188`). `McpHost` (`api.rs:502`, 140 methods) is implemented in `core/mcp_ops.rs:2418`, and
the MCP router's `Service` holds `Arc<dyn McpHost>` (`mcp/mod.rs:318`). Most of the router halves of ws and mcp already
reach core only through these two traits. The direct paths left, measured with `syms`:

| From -> to | What it names (non-test) | Where it goes |
|---|---|---|
| ws -> core | `fork::history::{pending_history, inherited_page}` (`core/fork/history.rs:24`, `:43`, pure over `ThreadStore`), inbox types (`core/inbox_feed.rs:57`, `:103`, `:115`), `require_local_thread_for_command` (`core/commands.rs:31`, takes only `&dyn WsHost`) | ports |
| ws -> core | 5 host functions in `ws/remote_panel/mod.rs` (`host: &Host`) | core (host half) |
| ws -> control | `MachineDrainRegistry` (`control/machine.rs:61`), bound by `PeerAccess` (`ws/peer.rs:165`) | `DrainSource` port in peer |
| many -> server | `version()` (`server.rs:410`, the build stamp), `bind_exclusive` (`server.rs:511`) | `BuildInfo` in kit (§3 rule 6); `bind_exclusive` to kit |
| core, memory, pen_* -> ws::peer | `this_hello` (`ws/peer.rs:35`, needs the version), `PeerAccess` | peer |
| mcp -> core | `Host` in 10 host-side files, e.g. `use crate::core::Host` at `mcp/remote_dispatch.rs:44`; `extra_dispatch.rs` has a router half (`dispatch`, `mcp/extra_dispatch.rs:425`, calls `McpHost`) and a host half (`handle_host`, `mcp/extra_dispatch.rs:517`, takes `&Host`); plan-mode helpers (`is_plan_mode_card` 9 uses, `plan_mode_read_only_error` 6) | host halves to core; helpers to ports |
| core -> mcp | `listed` (`mcp/mod.rs:220`, used at `core/actor.rs:80`), `keys`, `key_domains`, `code_mode` probe store, `cell_recover`, `workspace_path`, outbound caps, `schedule` argument types and validators, `remote_dispatch` (host side) | catalog crate, ports, core |
| cli -> control | `redact_value` (`control/mod.rs:27`, 32 uses, pure), machine validators, settings descriptors and CLI parsing | secrets (redaction), ports (control model) |
| service -> server | `service_host`, `ensure_host_absent`, `request_stop_expecting`, `service_stopping`, `process_gone`, `read_host_json` | service crate (host-process helpers) |
| core -> service | `FleetUpdater` (`Inner` field, `core/mod.rs:728`) | stays in service; core depends on service |

`impl Host` blocks outside `core/` at `513b52078b8`: `grants.rs:314`, `control/gate.rs:635`, `projects/scripts.rs:933`,
`thread_actions/mod.rs:1179`, `thread_actions/title.rs:56` and `thread_actions/title.rs:200` (the `search/wrapper.rs` one
PART_HOT lists is gone). All of them move with core, so none needs a trait.

### 1.4 Edges the count missed (Fable review, checked against the code)

These hide behind `super::` paths, grouped imports or the split-file glob, and each would make one L5 crate name another:

| Item | Defined at | Used by | Where it goes |
|---|---|---|---|
| task-local `ACTIVE_CODE_CELL_CALL`, `current_active_code_cell`, `ActiveCodeCellCall` | `mcp/code_run.rs:32-40` | router (`mcp/mod.rs:3379` scopes it) and the authorization gates `control/gate.rs:596`, `grants.rs:345`, `scheduled_tasks/gate.rs:447`, `cua/desk.rs:704`, `mcp/extra_dispatch.rs:929` | ports (one task-local, one crate) |
| extra_dispatch argument structs, `check_decode` / `decode_arg`, `is_approval_gated_write_path` | `mcp/extra_dispatch.rs:53-368`, `:568` | router `validate` / `mcp/mod.rs` and the host `handle_*` functions | ports |
| `invalid` with `signature` | `mcp/mod.rs:1116`, `mcp/mod.rs:1077` | 35 calls in `mcp/control_extended.rs` (host half) | ports |
| `device_dispatch::handles`, `control_extended::handles` | `mcp/device_dispatch.rs:34`, `mcp/control_extended.rs:176` | router (`mcp/mod.rs`) and core (`core/mcp_ops.rs`) | ports |
| `remote_dispatch::precheck_*` (pure) with `MAX_ORIGIN_REPORT_SUMMARY_UTF16` | `mcp/remote_dispatch.rs:102`, `:168`, `:254`, `:288`, `:58` | router `mcp/mod.rs:3108-3129` | ports (the rest of `remote_dispatch.rs` is host side and stays whole) |
| `bot::asks::check`, `core::mcp_ops::outside_client_for_caller` | `bot/asks.rs:55`, `core/mcp_ops.rs:74` | router (`mcp/mod.rs`, `mcp/describe.rs`) | ports |
| `clear_panel_machine`, `is_mutating_panel_frame`, private `mod validate` | `ws/remote_panel/mod.rs:40`, `:81`, `:12` | `mcp/remote_dispatch.rs` and the 5 host functions of the same file | ports |
| `build_peer_host_status` (+ `_with_telemetry`), take `&dyn WsHost` | `ws/peer.rs:58`, `:67` | `mcp/host_status.rs:288`, `mcp/schedule.rs:887` | ports |
| `vcs_refs::reply_for_host` (`&dyn WsHost`) | `vcs_refs.rs:796` | ws | ports (rest of vcs_refs to mesh) |
| `scheduled_tasks` store, time and record types (`ScheduleStore`, `MIN_INTERVAL_MS`, `format_rfc3339_ms`; sqlite and contracts only) | `scheduled_tasks/store.rs`, `scheduled_tasks/time.rs`, `scheduled_tasks/mod.rs` | `cli/domains/schedule_cmd.rs:10`, `mcp/schedule.rs`, core's runner | ports (schedule model); runner and gate stay in core |
| `worktree::wiring::resolve_existing_thread_cwd` (takes only a card) with `WorktreeCwdError` | `worktree/wiring.rs:40`, `:22` (glue file) | `ws/remote_panel/validate.rs:72`, mcp extra_dispatch, docs, control_extended | goat2-host-worktree |
| `terminal/ws.rs`, `forge/ws.rs` glue (name only `WsHost` and their feature crates), with `ws::Tagged` (`ws/mod.rs:334`) if 1c did not move it | the 1c shims | `ws/mod.rs` (terminal 32 refs) and core: `core/commands.rs:1591`, `:5276`, `core/mod.rs:5749`, the `ws/remote_panel/mod.rs` host half, `ws/remote_panel/validate.rs:191` | ports |
| `checkpoint::serve_diff` / `serve_patch` (glue), `files/ws.rs`, `search/ws.rs` glue (core does not call them) | `checkpoint.rs:14` and the 1c shims | `ws/mod.rs:1294`, `:1304` | goat2-host-ws |
| `phone_pairing.rs` (takes `&dyn WsHost`) | `phone_pairing.rs:31` | ws, pen_service | goat2-host-ws |
| `pen_service::{pen_node, pen_channel}` (pure path helpers) | `pen_service.rs:179`, `:166` | `connect.rs:194`, `dev_import.rs:31` | peer |
| `server::HostJsonSnapshots` | `server.rs:194` | `lifecycle.rs:24` | service (host-process helpers) |
| `HostDiagnostics` glue (reads the version at `diagnostics/mod.rs:216`) | `diagnostics/mod.rs:94` | `send_trace.rs:5`, `api.rs` | goat2-host-diagnostics once BuildInfo exists |
| remote_links hello helpers (`ws_config`, `PeerHello`, `HelloCheck`, `HelloError`, `read_hello`) | `remote_links.rs:204`, `:232`, `:240`, `:246`, `:259` | `memory/links.rs:19`, `search/federated.rs:34` | peer |
| `search::federated::PenPeerSearchClient` (names `PenLinks`); the `PeerSearchClient` trait (`search/federated.rs:400`) is held by `SearchIndex` and stays in search | `search/federated.rs:413`, impl `:452` | the host's search wiring | mesh |
| `HostDreamLeaderOracle`, `resolve_host_dream_leader` (name mesh types); the rest of `dream.rs` is needed by `MemoryService` (`memory/service.rs:38`) | `memory/dream.rs:500`, `:523` | installed from core | mesh (implements the existing `DreamLeaderOracle` trait, `memory/dream.rs:469`) |
| `bot::decisions::InboxError` (wrapped by `InboxReadFailed`) | `bot/decisions.rs:169` | inbox types | ports |

The router-only task-local `ACTIVE_MCP_PROGRESS` (`mcp/code_run.rs:53`) stays in mcp; only `ACTIVE_CODE_CELL_CALL` moves.

### 1.5 Host and Inner

`Host` is `pub(crate) inner: Arc<Inner>` (`core/mod.rs:942`, `core/mod.rs:943`); `Inner` (`core/mod.rs:681`) has 108
fields. By the crate that will define each field's type after Wave 2: 53 are core-local, std or `goat2_contracts`; about
35 are services of feature crates (screen 6, secrets 5, worktree 3, projects 3, cursor 2, assets 2, kit 4, and one each
for terminal, device, checkpoint, forge, html_render, skills, gateway, engines, search, memory, diagnostics); 7 are mesh
(pen_links 2, remote_links, control_plane, remote_update, remote_update_dispatch, phones); 3 are the shared MCP model
(`code_mode_probes` at `core/mod.rs:758`, `cell_recovery` at `core/mod.rs:829`, `keys` at `core/mod.rs:895`); 2 are
service (`fleet_updater` at `core/mod.rs:728`, `ssh_transport`); 1 is peer (`overflow_trigger` at `core/mod.rs:716`);
`remote_dispatch` (`core/mod.rs:720`) is core's own.

**Decision: `Inner` stays whole in goat2-host-core.** Only the imports of its field types change. Splitting it into
domain structs gives no build-time gain (everything that touches `Inner` is core anyway) and is a behaviour risk; it is
listed under §7.

Revisited after W3 in [PART_HOT_W4.md](PART_HOT_W4.md) §2 at `9a3113c5b50`: `Inner` has grown to 156 fields and
61 mutexes. The build-time half of this decision still holds (Stage A gives about 0 s); W4 regroups the fields into
domain sub-structs so domain-local locks become private, and keeps the shutdown-fence locks flat.

### 1.6 Paths other crates use

`crates/goat2-host/tests` (87 files) name 185 distinct `goat2_host::<a>::<b>` paths, 1,091 times. The most used:
`engine` 233, `api` 186 (`api::WsHost` 35), `store` 98, `server` 68 (`server::start_with_engine` 40), `core` 62,
`worktree` 57, `thread_actions` 44, `ws` 41 (`ws::peer` 14, `ws::router` 11), `bot` 40, `mcp` 29
(`mcp::remote_dispatch` 16, `mcp::router_with_challenge_store` 6). `goat2-parity` drives the host over the wire and names
only one log filter (`crates/goat2-parity/mesh-start/real_run.py:43`, `goat2_host::pen_service`, which stays in the
facade). Every path keeps resolving: the facade keeps one shim per module (§3 rule 1).

### 1.7 Build time (measured once on juns-macbook-pro, `CARGO_BUILD_JOBS=6`, kache warm)

| Run | Wall | goat2-host lib | frontend / codegen | 3 bins | Load (1 min) before -> after |
|---|---|---|---|---|---|
| `cargo build -p goat2-host --timings` at `513b52078b8` | 103.6 s | 98.8 s | 86.3 s / 12.5 s | 4.2 + 2.3 + 2.0 s | 11.0 -> 8.9 |
| same, after a one-line comment in `core/mod.rs` | 132.8 s | 127.1 s | 109.3 s / 17.8 s | 5.1 + 3.3 + 2.9 s | 7.6 -> 17.1 |

Both runs compiled only goat2-host (dependencies came from kache), and a 1c lane was building on the same Mac, so the
second run is slower than the first. Any facade edit costs the full 100-130 s today: the facade is one crate and almost
all of it is frontend time (type and borrow checking), which grows with the lines in the crate.

Estimate after Wave 2, scaling the measured 98.8 s for 291k non-test lines (about 0.34 s per 1k lines at that load) plus
about 9 s for the three bins:

| Edit in | Rebuilds | Estimate |
|---|---|---|
| core | core (about 93k) + facade (about 7k) + bins | about 43 s |
| ws | ws (about 10k) + facade + bins | about 15 s |
| mcp | mcp router (about 9k) + facade + bins | about 14 s |
| cli | cli + connect (about 13k) + facade + bins | about 15 s |
| ports, or a feature crate | that crate, every crate above it (ports, core, ws, mcp, cli), facade, bins | about 50 s (after 1c alone: about 61 s for any facade edit) |

Caveats: these are linear estimates, not measurements; core holds large async bodies that may cost more than the
average 0.34 s per 1k lines; the ws, mcp and cli rows hold only if §1.4's items move as §4 says (otherwise an L5 crate
names another and rebuilds with it). The larger gain is in tests (`cargo test -p goat2-host-ws` builds and runs only
ws's unit tests); test-binary times were not measured (§7). W2-core re-measures (§6).

## 2. Target tree

```text
L1  goat2-host-kit          + BuildInfo (runtime build stamp), bind_exclusive, normalize_alias
L1  goat2-host-peer         + PeerAccess, DrainSource port, this_hello, SERVICE ("goat2"), pen_node / pen_channel,
                            remote_links hello helpers (ws_config, PeerHello, HelloCheck, HelloError, read_hello)
L1  goat2-host-mcp-catalog  registry.json, catalog/*.json, catalog.rs, SCREEN_TARGET_API, registry() / entry() /
                            listed() / version(), a CATALOG_DIR constant for readers by path
L1  goat2-host-api, goat2-host-store, goat2-host-testkit (unchanged)
L2  goat2-host-device       device/ (10.4k, names no Host, needs only http_guard and util)
L2  goat2-host-service      service/ + update + config + ssh + the host-process helpers of server.rs (about 22k)
L2  Wave 1 feature crates   (+ providers/mod.rs and engine/acp.rs into goat2-host-engines, HostDiagnostics into
                            goat2-host-diagnostics, resolve_existing_thread_cwd into goat2-host-worktree, the memory
                            files 1c left (service, peer, links, dream minus its leader oracle) into goat2-host-memory)
L3  goat2-host-mesh         pen_links, remote_links, remote_update, remote_update_dispatch (minus its one Host
                            function), phones, control_plane, vcs_refs (minus reply_for_host), send_trace,
                            PenPeerSearchClient and HostDreamLeaderOracle (about 18k; needs goat2-host-memory)
L3  Wave 1c crates          cua, projects, forge, terminal
L4  goat2-host-ports        WsHost, McpHost, HtmlRenderArgs, HostDiagnosticsArgs, inbox types (+ InboxError), fork
                            history, plan-mode helpers, control model, every §1.4 item marked "ports" (code-cell
                            task-local, extra_dispatch argument types and decoders, invalid, handles(), prechecks,
                            asks::check, outside_client_for_caller, remote_panel validate and frame helpers,
                            build_peer_host_status, reply_for_host, schedule model, terminal/ws.rs and forge/ws.rs), shared MCP model (keys, key_domains, code_mode probe store,
                            cell_recover, workspace_path, outbound caps, schedule argument types and validators, bot
                            decision argument types, AlertsError)
L5  goat2-host-core         core, bot, control (host part), thread_actions, scheduled_tasks (runner, gate),
                            grants, appearance, dev_import, lifecycle, every host half (mcp handle_host functions,
                            remote_dispatch host side, ws/remote_panel host functions) and every Wave 1 glue file
L5  goat2-host-ws           ws router, phone streams, phone_pairing, peer router (ws/peer.rs), remote_panel stream,
                            files/ws.rs and search/ws.rs glue, checkpoint's serve_diff/serve_patch
L5  goat2-host-mcp          MCP router: mod.rs, describe, code_run (minus the task-local), circuit_breaker, operations,
                            failure_classes and the router halves of the dispatch files
L5  goat2-host-cli          cli + connect (their 2-cycle stays inside one crate)
L6  goat2-host              server.rs (composition root, version stamps), pen_service, pen_supervisor, logging,
                            shell_environment, main.rs and the bins (goat2-host, goat2, acp mock), tests/, one shim per
                            module
```

The four L5 crates do not depend on each other. core and cli may use service (L2); ws and mcp use ports and below; only
the facade sees all of them and hands `Host` to the routers.

Differences from the sketch in PART_HOT §3, and why:

- **service is L2.** Measured: it names only the server helpers above, config, ssh, update, util, http_guard and
  `normalize_alias` (`remote_update.rs:109`, pure, moves to kit). cli (`cli/service_cmd.rs` renders units) and core
  (`FleetUpdater`) both need it, so it sits below them.
- **mesh is new.** The Pen-mesh modules name no `Host` (one function in `remote_update_dispatch.rs` aside), but `WsHost`
  returns their services (`PenLinks`, `Phones`, `RemoteUpdateCoordinator`), so they sit below ports. `pen_service` and
  `pen_supervisor` serve ws streams (`ws::WsOptions`, `ws::phone`) and stay in the facade next to `server.rs`;
  `phone_pairing.rs` and `vcs_refs::reply_for_host` take `&dyn WsHost` and go to ws and ports.
- **mcp-catalog is new, at L1.** `mcp/registry.json` changed 30 times in 7 days. In ports every tool change would rebuild
  every L5 crate; as its own crate it rebuilds catalog, core and mcp only.
- **device is new.** 10.4k lines, no `Host`, no feature dependency: a Wave 1 style leaf move.
- **Small ports live in the crate that consumes them.** A port in goat2-host-ports (L4) cannot be named by an L2 or L3
  feature crate, and one shared L1 crate of small ports would rebuild every feature crate whenever any port changed. So
  `DrainSource` lives in goat2-host-peer and `ProvidersHost` in goat2-host-engines (the dream leader oracle already has
  its trait, `DreamLeaderOracle`).
  The method groups keep one vocabulary across crates: *HostRuntime* (`track`: register a task the host aborts on
  shutdown), *ThreadLog* (`store`, `publish_refreshed`), *ThreadGate* (fence and authorize a write), *SessionControl*
  (start, stop or interrupt a run). A group becomes a shared L1 trait only when a second crate needs the same one.
  (PART_HOT §3 has no numbered port list; this is the list.)
- **WsHost and McpHost move whole.** No method is added, removed or renamed in Wave 2. Splitting `McpHost` (140
  methods) by role is a later readability change; it would not change build times, since any port change rebuilds every
  implementer and caller anyway.

## 3. Rules on top of PART_HOT §4

1. Same shims as Wave 1: a moved module leaves a shim at its old path (`src/ws/mod.rs` becomes `pub use goat2_host_ws::*;`
   plus any glue). `crate::ws::...` and `goat2_host::ws::...` keep resolving. Only the W2-core lane edits
   `crates/goat2-host/src/lib.rs`.
2. **Split files keep both halves at the old path.** When a file holds a router half and a host half (the mcp dispatch
   files, `mcp/remote_dispatch.rs`, `ws/remote_panel/mod.rs`), the router half moves to the new crate and the host half
   stays in the facade file of the same name, which adds `pub use goat2_host_mcp::<file>::*;`. Local items shadow the
   glob, so both `crate::mcp::extra_dispatch::handle_host` and `crate::mcp::extra_dispatch::dispatch` keep resolving and
   core's callers do not change. A glob carries only `pub` names: private helpers, private modules (`mod validate`,
   `mod stream`) and `pub(in crate::...)` items (`ws/remote_panel/stream.rs:58`,
   `mcp/key_domains/operation_cancel.rs:6`, `:7`, `:28`) that the other half needs become `pub`. W2-core later moves the
   host halves with core; its shim for a split file holds two globs under a local `pub mod`.
3. **Shared items go down.** An item used by both a router half and a host half (or core) goes to goat2-host-ports or
   lower, never into one of the L5 crates. A `static`, `OnceLock` or `task_local!` lives in exactly one crate (two
   copies would split state silently); each lane's report lists every one it moved and where it now lives. Gate for
   W2-ws and W2-mcp: temporarily remove the glob re-export from each kept host half and the module-level shim glob
   (`pub use goat2_host_ws::*;` / `pub use goat2_host_mcp::*;`), run `cargo check -p goat2-host`, list what no longer
   resolves in files bound for core, restore the globs. The list must hold nothing but items that now live in ports or
   lower.
4. Moved bodies are byte-identical apart from `pub(crate)` -> `pub`, path aliases and the port calls a brief names.
   Proof per lane: `git diff -M90% --stat` for whole-file moves, and `git diff --color-moved=dimmed-zebra
   --color-moved-ws=allow-indentation-change` for split files (moved blocks are dimmed; every bright line is a real edit
   and is listed in the report).
5. Test counts: record `cargo test -p goat2-host -p <touched crates> -- --list 2>/dev/null | grep -c ': test$'` before and
   after; the totals are equal, or differ only by tests the brief names. Tests that build a `Host` or start a server
   (`Host::open`, `open_with_factories`, `server::start*`) stay in the facade next to the shim (`<module>/host_tests.rs`), as
   in Wave 1. Measured: ws has 9 such builders (`ws/mod.rs`, `ws/phone.rs`), mcp 6 (`mcp/tests.rs`, `mcp/keys.rs`,
   `mcp/extra_dispatch.rs`, `mcp/part5_ops.rs`, `mcp/remote_dispatch.rs`). Tests that re-run the test binary by test name
   (`config.rs:335`, `service/env.rs:218`, `service/systemd.rs:3628`) pass silently when the name no longer matches: the
   lane fixes the module layout so the names still match, and its report shows each child ran exactly one test.
6. **BuildInfo.** kit gets `build_info::set(version: String)` (first call wins), `build_info::is_set()` and
   `build_info::version() -> String`, which returns kit's `CARGO_PKG_VERSION` ("0.0.0", the base every crate shares) until
   set. The facade calls `set` with `server::version()` (`server.rs:410`, unchanged and still the only place with
   `option_env!`) in all three entry points: `main.rs`, `server::start*` and the CLI (`bin/goat2.rs` has its own `main`;
   it calls one facade function that does `set` and then runs the CLI, because `cli::run_args` (`cli/mod.rs:82`) does not). Low crates then never rebuild on a new commit. Version readers that
   switch to `build_info::version()` when their module leaves the facade: `ws/phone.rs:73`, `:103`, `ws/peer.rs:40`,
   `:121`, `core/mod.rs:1291`, `core/commands.rs:8271`, `mcp/host_status.rs:380`, `service/updater.rs:1535`,
   `cli/update_cmd.rs:313`, `diagnostics/mod.rs:216`. Proof: two facade integration test files, each its own
   process (`is_set` is process-global, so a test inside the shared facade test binary would pass or fail by test
   order): one asserts `!is_set()` before and `is_set()` after `server::start*`, the other the same around the facade CLI
   entry; and one stamped Dev build (`scripts/build-dev-app.sh`, which sets `GOAT2_BUILD_VERSION`) shows that
   `goat2-host --version`, the mesh hello and `goat2 update check` report the same version. `env!("CARGO_PKG_VERSION")` at
   `cli/update_cmd.rs:324` and `mcp/environment.rs:151` becomes the new crate's version; all crates are "0.0.0" today, so
   the value does not change, but the lane notes it.
7. Layer check and ratchets as in PART_HOT §7; `goat2-host-src-lines` only goes down.

## 4. Lanes

### 4.1 Can start now, while Wave 1c lands

None of these edits a file a 1c lane moves. The one overlap risk is goat2-host-peer: if a 1c terminal or assets lane
moves `ws::Tagged` / `ws::Sub` into peer, W2-boot rebases on it (check the ledger before dispatch).

| Lane | Branch | Scope | New trait | Machine | Needs | Estimate | Landed |
|---|---|---|---|---|---|---|---|
| W2-0 | `goat2_hot_w2_0` | empty crates with layers and a `test-support = []` feature for device, service, mesh, mcp-catalog, ports, core, ws, mcp, cli; root `[workspace.dependencies]` (`Cargo.toml:34-56`) and `crates/goat2-host/Cargo.toml` pre-filled, dev-dependencies with `features = ["test-support"]` as for the five Wave 1 crates (`crates/goat2-host/Cargo.toml:121-128`) (PART_HOT §4 rule 3 forbids lanes from editing them) | none | any; desk commit | `513b52078b8` | 0.5 h | done, `b584cdc8b90` |
| W2-boot | `goat2_hot_w2_boot` | BuildInfo in kit (§3 rule 6); `bind_exclusive` -> kit; `PeerPolicy`, `PeerAccess`, `this_hello` (`ws/peer.rs`), `SERVICE`, `pen_node`, `pen_channel` (`pen_service.rs`) and the remote_links hello helpers -> peer; `HostDiagnostics` glue (`diagnostics/mod.rs`) -> goat2-host-diagnostics | `goat2_host_peer::DrainSource: Debug + Send + Sync` (`state`, `add_change_listener`, `remove_change_listener`: the 3 calls `PeerAccess` makes, `ws/peer.rs:149`, `:193`, `:320`), implemented by `MachineDrainRegistry` | Linux cc + Windows `cargo check` (`bind_exclusive` has unix and windows branches) | W2-0 | 3 h | done, `1cccd56f116` |
| W2-device | `goat2_hot_w2_device` | `device/` (17 files) -> goat2-host-device (L2) | none | Mac (simulator and emulator code) | W2-0 | 1.5 h | done, `b05c0e25fab` |
| W2-service | `goat2_hot_w2_service` | `service/` (8 files + fixtures), `update.rs`, `config.rs`, `ssh/`, the host-process helpers of `server.rs` (incl. `HostJsonSnapshots`), `normalize_alias` -> kit | none | Mac + Windows `cargo check` | W2-0; lands after W2-boot (both edit `server.rs`) | 2.5 h | done, `941fdda2677` |
| W2-engines | `goat2_hot_w2_engines` | `providers/mod.rs` and `engine/acp.rs` -> goat2-host-engines; `SigninLink` (`core/mod.rs:537`) and `ProviderList` (`providers/mod.rs:28`) -> engines | `goat2_host_engines::ProvidersHost` (6 methods, see brief); about 30 `host: &Host` parameters change type | Linux cc | W2-0 | 2.5 h | done, `2d414e33078` |
| W2-catalog | `goat2_hot_w2_catalog` | the catalog files and functions of §2 -> goat2-host-mcp-catalog (L1) | none | Linux cc | W2-0 | 1.5 h | done, `586f000aa65` |

### 4.2 After Wave 1c

| Lane | Branch | Scope | New trait | Machine | Needs | Estimate | Landed |
|---|---|---|---|---|---|---|---|
| W2-memA | `goat2_hot_w2_mem_a` | the memory glue 1c left in the facade (landed `43762cd2ba1`: `memory/{service,dream,mcp,commands,context,recall,links,peer}.rs`, 19.1k lines, none names `Host`; they stayed for `ws::peer`, `remote_links`, `pen_links` and `control_plane`) -> goat2-host-memory, `dream.rs` minus the leader oracle; `HostDreamLeaderOracle` and its tests stay in the facade file (split file) | none | Linux cc | W2-boot (1c memory landed) | 2 h | done, `b82882220d9` |
| W2-mesh | `goat2_hot_w2_mesh` | mesh modules of §2, `PenPeerSearchClient` and `HostDreamLeaderOracle` -> goat2-host-mesh (L3); `phone_pairing.rs` waits for W2-ws; `pen_links_integration_tests.rs` (builds a Host) stays | none | Linux cc | W2-memA | 3 h | done, `3faadd5074e` |
| W2-ports | `goat2_hot_w2_ports` | every "ports" row of §1.3 and §1.4, the shared MCP model, `api.rs`'s traits and args -> goat2-host-ports (L4); `redact_value` -> goat2-host-secrets; `resolve_existing_thread_cwd` -> goat2-host-worktree | none (whole traits move) | Linux cc, then a Mac `cargo check` | all of 1c, W2-boot, W2-engines, W2-catalog, W2-mesh | 5 h | done, `41862c39670` |
| W2-ws | `goat2_hot_w2_ws` | `ws/` router, `phone_pairing.rs`, `files/ws.rs` and `search/ws.rs` glue, checkpoint serve glue -> goat2-host-ws (L5); host half of `ws/remote_panel/mod.rs` stays | none | Linux cc | W2-ports | 3 h | done, `f39a4d74c2d` |
| W2-mcp | `goat2_hot_w2_mcp` | router files and router halves -> goat2-host-mcp (L5); host halves stay | none | Linux cc | W2-ports | 5 h (hand split of 9 files, the riskiest lane) | done, `be597e8fb17` |
| W2-cli | `goat2_hot_w2_cli` | `cli/` + `connect.rs` -> goat2-host-cli (L5) | none | Linux cc + Windows `cargo check` | W2-ports, W2-service | 2 h | done, `cf97ad28d24` |
| W2-core | `goat2_hot_w2_core` | everything left except `server.rs`, `pen_service.rs`, `pen_supervisor.rs`, `logging.rs`, `shell_environment.rs`, `main.rs`, `bin/` -> goat2-host-core (L5); facade `lib.rs` becomes the list of shims | none | Mac (full gate) + Linux post-merge + Windows check | W2-ws, W2-mcp, W2-cli | 4 h | done, `e152788a075` |

Critical path: W2-0 -> W2-boot (3 h, during 1c) -> W2-memA (2 h; 1c memory has landed, so it can follow W2-boot at once) -> W2-mesh (3 h) -> W2-ports (5 h)
-> W2-mcp (5 h) -> W2-core (4 h), about 19 h of lane time after 1c memory lands, plus merge trains. W2-ws and W2-cli run
beside W2-mcp. If late, drop in this order: W2-device, W2-cli (neither blocks another lane).

### 4.3 Who solves the Wave 1 leftovers

- **engines residue** (`providers/mod.rs` + `engine/acp.rs`, about 8k lines kept in the facade because of `&Host`):
  W2-engines. `acp.rs` names no `Host`; it stayed only for `ProviderInstance` and `RegistryAgents` from providers, so it
  moves with providers. Non-test providers code reaches `Host` for six things: `track` (6 places), `publish_refreshed`,
  `signin_links`, `store`, the host's own `Providers` (`providers/mod.rs:724`) and the sandbox probe's gate reason
  (`providers/mod.rs:2195`); `ProvidersHost` carries those.
- **memory peer glue** (`PeerAccess`, `this_hello`, `read_hello`): W2-boot moves them to peer; W2-memA moves the memory
  files 1c had to leave, before W2-mesh (mesh's `pen_links.rs:2449-2514` names `MemoryService` and `memory::links`).
  `dream.rs` goes with them because `MemoryService` builds the dream engine; only its leader oracle
  (`HostDreamLeaderOracle`, which names `PenLinks` and the control plane, `memory/dream.rs:504`) stays behind and moves to
  mesh in W2-mesh.
- **`ws::Tagged` / `ws::Sub`** (`ws/mod.rs:334`, `ws/mod.rs:156`): terminal (`terminal/ws.rs`, 7 uses) and files name them.
  The 1c terminal and assets lanes either keep that glue in the facade or move the two items to peer. W2-ports takes
  `terminal/ws.rs` and `forge/ws.rs` (core calls them) with `Tagged`; W2-ws takes `files/ws.rs` and `search/ws.rs`.
- **`sandbox.rs`** (used only by projects, needs `config`): the 1c projects lane decides; otherwise it goes to core.
- **other Wave 1 glue** (worktree's five files except `resolve_existing_thread_cwd`, `cua/desk.rs`, `projects/scripts.rs`,
  the secrets, checkpoint and gateway shims): W2-core moves them with core. Returning any of them into its feature crate
  behind a small port is a later, optional lane each.

### 4.4 Showing that behaviour did not change

Per lane: the rename and moved-block diffs (§3 rule 4); equal test counts (§3 rule 5); the module's tests and the facade
tests left for it; `goat2-parity` green; `cargo check -p goat2-host --tests` (the 87 integration test files still compile
against `goat2_host::*`); `mcp/tests/registry_contract.rs` unchanged and green for W2-catalog, W2-ports and W2-mcp; the
glob-removal check (§3 rule 3) for W2-ws and W2-mcp; the BuildInfo tests and the stamped-build check (§3 rule 6). Trains as
in PART_HOT §5: `lane-merge --full-tests` on a Mac with `RUST_TEST_THREADS=4`, Linux `cargo test -p 'goat2-host*'` (goat2-host and every goat2-host-* crate), parity.

Review (AGENTS.md "Review rules"): one independent review for W2-boot (`PeerAccess` is the mesh authorization gate),
W2-service (process control), W2-mesh (remote update authorization), W2-ports (keyed MCP records, plan-mode refusals, the
code-cell task-local the gates read) and W2-mcp (the authorize/handle split decides who may write); a light structure check
for the rest. Follow-up rounds go to the same reviewer (`continueFrom`).

## 5. Risks and rollback

- **Authorization drift in split files.** `authorize_extra_write`, `precheck_write`, the part5 authorizers and the
  `remote_dispatch::precheck_*` calls decide who may write; a half that lost a call would let a write through. Mitigation:
  the moved-block diff, the existing denial tests, the glob-removal check, and the W2-mcp reviewer lists every
  `authorize_*` / `precheck_*` call site before and after.
- **Duplicated state.** A `static`, `OnceLock` or `task_local!` reachable from two crates under two copies would split
  silently: the code-cell task-local (`mcp/code_run.rs:35`) is set by the router and read by the gates, so a second copy
  would make every gate see "no active cell". §3 rule 3 keeps each in one crate and lists it in the report.
- **BuildInfo unset.** A process that reads the version before `set` gets "0.0.0" instead of "0.0.0+<commit>". All three
  entry points call `set` first (§3 rule 6); the two single-process `is_set` tests and one stamped Dev build prove it.
- **Self-exec tests that pass without running** (§3 rule 5): the report shows each child ran one test.
- **`keys.rs` names core.** `mcp/keys.rs:91` lists `crate::core::command_receipts::DOMAIN` among the key domains. W2-ports
  moves that domain's definition with keys or registers it at startup; either is a visible edit for the reviewer.
- **Missed edges.** The script is lexical; §1.4 lists what review found. If another edge was missed, `check-layers.py` or
  the compiler refuses the lane, and the lane stops and reports instead of adding an upward dependency.
- **cfg(windows) code** in service, cli, server and projects is not type-checked on a Mac: W2-boot, W2-service, W2-cli and
  W2-core run `cargo check --workspace` on the Windows host.
- **Log targets follow the crate.** A moved module's implicit tracing target changes (`goat2_host::ws::...` becomes
  `goat2_host_ws::...`), and so does the `category` of its `host.jsonl` diagnostics lines. The default filter is plain
  `warn` (`GOAT2_LOG`, `main.rs:179`), so nothing disappears by default; explicit `target: "goat2_host::..."` strings
  (e.g. `grants.rs:591`, `control/gate.rs:577`) keep their names. A `GOAT2_LOG` or `RUST_LOG` filter that names a moved
  module must be updated; the only one in the repo names `pen_service`, which stays. Each lane greps for its module's
  old target in docs and scripts.
- **Rollback.** Every lane lands as one squash commit of moves on `goat2`. `git revert <sha>` restores the facade module
  (the shims make the revert mechanical); reverting an early lane (W2-0, boot, catalog, ports) first needs the later
  lanes that build on it reverted, newest first. Wave 2 changes no persisted data and no wire format.

## 6. Lane briefs (paste into `thread.launch`)

Common block, pasted first in every brief:

```text
Lane: <branch> · <machine> · Codex harness Opus main; review subagent Codex gpt-6.1-terra xhigh (same reviewer for
follow-ups, continueFrom). workspaceStrategy {type: worktree, baseRef: goat2, branch: <branch>, startFromOrigin: true}
Read first: AGENTS.md, docs/lanes/PART1.md, docs/lanes/PART_HOT.md (§3-7), docs/lanes/PART_HOT_W2.md (§1.4, §2-5),
docs/structure/41_host_crates.md. $goat-discipline, $cxc-loop (minimal ritual: the evidence below, not ceremony).
Behaviour changes are out of scope; a lane that needs one stops and reports. Moved bodies byte-identical except
visibility, path aliases and the port calls this brief names. Shims, split files and shared items per PART_HOT_W2 §3.
Do not edit crates/goat2-host/src/lib.rs (W2-core only) or the root/facade Cargo.toml dependency lists (W2-0 filled
them). Claim the module in /Users/jun/.cache/goat2/owner/coordinator2-ledger.md.
Gate: scripts/disk-preflight.sh; cargo fmt --check; cargo check --workspace --all-targets --locked; clippy -D warnings
on the new crate(s) + goat2-host; tests of the new crate(s) + the facade tests left for the module; goat2-parity;
pnpm check:ratchets (layer check); git diff -M90% --stat, and --color-moved for split files; test count before and
after (cargo test ... -- --list | grep -c ': test$'), both numbers in the report; every static / OnceLock /
task_local moved, and where it lives now.
Delivery: push the branch, then origin.report READY with the head SHA, the gate lines, the test counts and NOT RUN.
The coordinator's merge desk lands it (lane-merge --full-tests). Stop after READY.
Rules: never print process command lines or environments (ps -o pid,etime,comm only); tests use scratch data dirs and
port 0, never the live ~/.goat2; no toolchain changes; no load or flake proofs on juns-macbook-pro.
```

**W2-0** (desk commit, now)

```text
Scope: create crates goat2-host-device (layer 2), -service (2), -mesh (3), -mcp-catalog (1), -ports (4), -core (5),
-ws (5), -mcp (5), -cli (5): Cargo.toml with [package.metadata.goat2] layer and [features] test-support = [], an empty
lib.rs with a doc line. Add each to root [workspace.dependencies] and to crates/goat2-host/Cargo.toml: a normal
dependency, and a dev-dependency line with features = ["test-support"] like the five Wave 1 crates at
crates/goat2-host/Cargo.toml:121-128 (cfg(test) helpers such as phones.rs:566-608 become test-support items when their
crate moves; PART_HOT §6). Nothing moves.
Gate: cargo check --workspace --all-targets --locked; pnpm check:ratchets. Lands before any other Wave 2 lane.
```

**W2-boot** (Linux cc + Windows check, now)

```text
Scope: (1) goat2-host-kit: build_info::{set, is_set, version} (PART_HOT_W2 §3 rule 6); main.rs and server::start*
call set(server::version()) first; bin/goat2.rs calls a new facade function that calls set and then runs the CLI. (2) bind_exclusive (server.rs:511) and PortGuard -> kit; server.rs
re-exports. (3) goat2-host-peer: PeerPolicy, BoundDrainRegistry, PeerAccess, this_hello from ws/peer.rs (ws/peer.rs
re-exports them and keeps peer_router; hello_for_host is used only in ws/peer.rs and stays); SERVICE, pen_node,
pen_channel from pen_service.rs; ws_config, PeerHello, HelloCheck, HelloError, read_hello from remote_links.rs (each
old file re-exports). (4) New trait goat2_host_peer::DrainSource: Debug + Send + Sync {state, add_change_listener,
remove_change_listener}; impl for control::machine::MachineDrainRegistry; PeerAccess::bind_drain_registry takes
Arc<dyn DrainSource>. (5) diagnostics/mod.rs (HostDiagnostics, options, snapshot) -> goat2-host-diagnostics, reading
the version through build_info; its Host-building tests stay in the facade.
New tests: two facade integration test files, each its own process: !is_set() before and is_set() after
server::start, and the same around the facade CLI entry. Gate extra: cargo check on Windows.
Review: independent (PeerAccess is the peer authorization gate): every peer_may and drain path unchanged.
```

**W2-device** (Mac, now)

```text
Scope: device/ (17 files) -> goat2-host-device, layer 2, Wave 1 style (shim per 41_host_crates rules). Callers (core
Inner devices, mcp/device_dispatch.rs, server.rs) keep crate::device paths. Mac because the simulator/emulator tests
are macOS-only; also cargo check --workspace on Linux. Review: light.
```

**W2-service** (Mac + Windows check, now; lands after W2-boot)

```text
Scope: service/ (+fixtures), update.rs, config.rs, ssh/ -> goat2-host-service, layer 2, with the module layout
goat2_host_service::{service, config, update, ssh} so the self-exec test names (config.rs:335, service/env.rs:218,
service/systemd.rs:3628) still match; the report shows each child ran exactly one test. Move the host-process helpers
from server.rs (service_host, ensure_host_absent, request_stop_expecting, service_stopping, process_gone,
read_host_json, service_busy_threads, HostJson, HostJsonSnapshots) into goat2-host-service; server.rs re-exports them.
remote_update::normalize_alias (remote_update.rs:109) -> goat2-host-kit; remote_update.rs re-exports. Version reads go
through kit build_info (W2-boot). fleet_updater's Host-using tests (service/fleet_updater.rs:3314) stay in the facade.
Rebase on W2-boot before READY (both edit server.rs). Gate extra: cargo check --workspace on the Windows host
(service/windows.rs). Review: independent (process control: stop, restart, unit install).
```

**W2-engines** (Linux cc, now)

```text
Scope: providers/mod.rs and engine/acp.rs -> goat2-host-engines, next to engine/ and providers/settings that 1b moved.
SigninLink (core/mod.rs:537) and ProviderList (providers/mod.rs:28) -> engines. New trait
goat2_host_engines::ProvidersHost: Send + Sync covering every non-test use of Host in providers/mod.rs: track
(core/mod.rs:2412), publish_refreshed (core/mod.rs:2474), signin_links (core/mod.rs:3363), store, providers() (the
host's own Providers, providers/mod.rs:724), sandbox_gate_reason() -> Option<String> (providers/mod.rs:2195), and a way
to clone itself into spawned tasks; impl for Host in core. If another use turns up, add it and list it in the report.
Tests that build a Host -> facade providers/host_tests.rs (report the count). No change to probing, publishing order or
secret handling. Review: light; the reviewer checks every spawned task is still tracked.
```

**W2-catalog** (Linux cc, now)

```text
Scope: goat2-host-mcp-catalog, layer 1: mcp/catalog.rs, mcp/catalog/*.json, mcp/registry.json, SCREEN_TARGET_API
(mcp/mod.rs:56) and the registry(), entry(), listed() (mcp/mod.rs:220) and version() (mcp/mod.rs:223) functions.
mcp/mod.rs re-exports them, so core/actor.rs:80 and every other crate::mcp::listed caller stays as it is. Export a
CATALOG_DIR constant (from the new crate's CARGO_MANIFEST_DIR) and SOURCES; the five readers by path follow it:
core/mcp_ops.rs:10088, core/mcp_ops.rs:12948, core/instructions.rs:1070, crates/goat2-host/tests/dev_import.rs:852,
crates/goat2-host/tests/mcp_part5_ops.rs:332 (path edits only, listed in the report).
Gate extra: mcp/tests/registry_contract.rs unchanged and green. Review: light.
```

**W2-memA** (Linux cc, after W2-boot)

```text
Scope: the memory glue the 1c memory lane (43762cd2ba1) left in the facade: memory/service.rs, dream.rs, mcp.rs,
commands.rs, context.rs, recall.rs, links.rs, peer.rs (19.1k lines; none names Host; they stayed for ws::peer,
remote_links, pen_links and control_plane) -> goat2-host-memory, now that PeerAccess, this_hello and read_hello live
in goat2-host-peer.
memory/dream.rs goes too (MemoryService builds the dream engine, memory/service.rs:38-41) except HostDreamLeaderOracle
and resolve_host_dream_leader (memory/dream.rs:500, :523) and their tests, which stay in the facade file of the same
name (split file) for W2-mesh. Review: light.
```

**W2-mesh** (Linux cc, after W2-memA)

```text
Scope: pen_links.rs, pen_links_tests.rs, remote_links.rs (+tests), remote_update.rs, remote_update_dispatch.rs,
phones.rs (+tests), control_plane/, vcs_refs.rs (+tests) minus reply_for_host (vcs_refs.rs:796, stays for W2-ports),
send_trace.rs (needs goat2-host-diagnostics from W2-boot), PenPeerSearchClient (search/federated.rs:413; the
PeerSearchClient trait stays in goat2-host-search) and HostDreamLeaderOracle (the facade half W2-memA left)
-> goat2-host-mesh, layer 3. phone_pairing.rs takes &dyn WsHost and waits for W2-ws. pen_links_integration_tests.rs
builds a Host and stays. The one Host-naming function in remote_update_dispatch.rs stays in the facade file of the
same name (PART_HOT_W2 §3 rule 2). pen_service.rs and pen_supervisor.rs stay. Review: independent (mesh links, remote
update authorization).
```

**W2-ports** (Linux cc, then a Mac check; after all of 1c, W2-boot, W2-engines, W2-catalog, W2-mesh)

```text
Scope: goat2-host-ports, layer 4. Move WsHost, McpHost, HtmlRenderArgs, HostDiagnosticsArgs (api.rs); the inbox types
(core/inbox_feed.rs:57-115) and bot::decisions::InboxError (bot/decisions.rs:169); core/fork/history.rs; the plan-mode
helpers (is_plan_mode_card, is_plan_mode_selection, plan_mode_read_only_error, interaction_mode_escalation_denied_error,
plan_mode_options_of, options_drop_plan_mode); core::commands::require_local_thread_for_command; the pure parts of
control (settings descriptors and CLI parsing, machine validators); every PART_HOT_W2 §1.4 row marked "ports": the
code-cell task-local, ActiveCodeCellCall and current_active_code_cell (mcp/code_run.rs:32-40), extra_dispatch argument
types, check_decode, decode_arg, is_approval_gated_write_path, mcp::invalid, remote_dispatch::precheck_*,
bot::asks::check, core::mcp_ops::outside_client_for_caller, ws/remote_panel's validate module and frame helpers,
build_peer_host_status(_with_telemetry), vcs_refs::reply_for_host, the schedule model (ScheduleStore, store.rs,
time.rs, record types), device_dispatch::handles and control_extended::handles, terminal/ws.rs and forge/ws.rs (core
calls them; core/commands.rs:1591, :5276) with ws::Tagged if 1c did not move it, and the companions these need
(mcp::signature, WorktreeCwdError, MAX_ORIGIN_REPORT_SUMMARY_UTF16). ACTIVE_MCP_PROGRESS (mcp/code_run.rs:53) is
router-only and stays in mcp; the shared MCP model (mcp/keys.rs, mcp/key_domains/, mcp/code_mode.rs, mcp/cell_recover.rs,
mcp/workspace_path.rs, the outbound caps, the schedule argument types and validators, the bot decision argument types,
AlertsError). control::redact_value and its sorted helpers -> goat2-host-secrets::redact.
worktree::wiring::resolve_existing_thread_cwd -> goat2-host-worktree. mcp/keys.rs:91 names
core::command_receipts::DOMAIN: move that domain with keys or register it at startup; report which. Every old path
re-exports. No trait method changes.
Gate extra: registry_contract tests; cargo check on a Mac (WsHost names screen and cua types). Review: independent
(keyed MCP records, plan-mode refusals, the code-cell task-local the gates read).
```

**W2-ws** (Linux cc, after W2-ports)

```text
Scope: goat2-host-ws, layer 5: ws/ (router, phone streams, peer router, remote_panel stream, remote_thread),
phone_pairing.rs, the files/ws.rs and search/ws.rs glue the 1c lanes left, and checkpoint's serve_diff / serve_patch
(checkpoint.rs:14). terminal/ws.rs and forge/ws.rs went to ports (W2-ports). The five host functions of ws/remote_panel/mod.rs stay in the facade file of the same
name. Tests that build a Host (ws/mod.rs, ws/phone.rs; 9 builders) -> facade ws/host_tests.rs. ws::Tagged / ws::Sub:
whatever 1c left. Gate extra: the glob-removal check of PART_HOT_W2 §3 rule 3. Review: light.
```

**W2-mcp** (Linux cc, after W2-ports)

```text
Scope: goat2-host-mcp, layer 5: mcp/mod.rs, describe.rs, code_run.rs (minus the task-local, now in ports),
circuit_breaker.rs, operations.rs, failure_classes.rs, the tests that use a fake McpHost (mcp/tests.rs,
mcp/tests/code_mode.rs, mcp/tests/operation.rs; check each for Host use), and the router halves of extra_dispatch,
part5_ops, control_extended, device_dispatch, environment, host_status, docs and schedule. remote_dispatch.rs has no
router half left once W2-ports took its prechecks; it stays whole for core. Every handle_host / host: &Host function
stays in the facade file of the same name, which re-exports the crate's half (PART_HOT_W2 §3 rule 2).
ACTIVE_MCP_PROGRESS stays in this crate. Report per file: lines moved, lines kept, the color-moved diff.
Gate extra: the glob-removal check of PART_HOT_W2 §3 rule 3. Review: independent; the reviewer lists every
authorize_* / precheck_* call site before and after.
```

**W2-cli** (Linux cc + Windows check, after W2-ports and W2-service)

```text
Scope: goat2-host-cli, layer 5: cli/ + connect.rs. cli uses control::redact_value (now in secrets), the control
validators, settings parsing and ScheduleStore (now in ports), goat2-host-service (service, update, config,
host-process helpers), pen_node (now in peer) and server::{get_health, status} (move them with the host-process helpers
or pass them in; report which). bin/goat2.rs keeps calling the facade CLI entry W2-boot added (set, then run).
Gate extra: cargo check on Windows. Review: light.
```

**W2-core** (Mac, full gate; after W2-ws, W2-mcp, W2-cli)

```text
Scope: goat2-host-core, layer 5: core/, bot/, control/ (host part), thread_actions/, scheduled_tasks/ (runner, gate),
grants.rs, appearance/, dev_import.rs, lifecycle.rs, sandbox.rs (if still here), every host half and Wave 1 glue file
in the facade. goat2-host keeps server.rs, pen_service.rs, pen_supervisor.rs, logging.rs, shell_environment.rs,
main.rs, bin/, tests/, and lib.rs rewritten as one shim line per module (this lane alone edits lib.rs; split files get
two globs under a local pub mod). Inner moves whole. Tests move with core except those that call server::* (e.g.
core/card_order_tests.rs, lifecycle.rs's tests), which stay in the facade.
Gate: lane-merge --full-tests on a Mac; Linux cargo test -p goat2-host -p goat2-host-core after merge; Windows cargo
check. Measure once on an idle lane Mac (CARGO_BUILD_JOBS=6): cargo build -p goat2-host, then after a one-line comment
in goat2-host-core's core/mod.rs, then in goat2-host-ws; compare with PART_HOT_W2 §1.7. Review: light (structure only;
pure moves on top of reviewed lanes).
```

## 7. Later, not in Wave 2

Splitting `Inner` into domain structs (designed in [PART_HOT_W4.md](PART_HOT_W4.md)); splitting `McpHost` by role; returning Wave 1 glue (worktree's five files,
`cua/desk.rs`, `projects/scripts.rs`) into its feature crates behind small ports; one integration-test binary per crate
and cargo-nextest `rdeps()` filters (PART_HOT §8). Not measured here: test-binary build times, and build times on an idle
machine.

## Sources

- matklad, Large Rust Workspaces (flat `crates/`, one workspace from 10k to 1M lines):
  https://matklad.github.io/2021/08/22/large-rust-workspaces.html
- openai/codex `codex-rs` workspace (`core`, `protocol`, `app-server`, `app-server-protocol`, `cli`, ...):
  https://github.com/openai/codex/blob/main/codex-rs/Cargo.toml ; core as the business logic several front ends reuse:
  https://github.com/openai/codex/blob/main/codex-rs/core/README.md . codex's app-server depends on core directly; Wave 2
  inverts that (ws and mcp depend on ports) so a core edit does not recompile them.
- Ports as traits, adapters as their implementations:
  https://www.howtocodeit.com/guides/master-hexagonal-architecture-in-rust
- uv keeps traits shared by many crates in one small crate to break cycles:
  https://raw.githubusercontent.com/astral-sh/uv/main/crates/uv-types/src/traits.rs
