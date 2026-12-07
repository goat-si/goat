# Runtime memory, SQLite and Electron startup tuning (R4-MEM-RSS-3)

## Goal
Lower the resident memory of `goat2-host` on macOS, cut temp-file and read-syscall cost on the
host's hottest SQLite stores, and let the desktop renderer reuse compiled script across launches,
without changing any schema, wire contract or default runtime mode.

## Baseline & Audit Evidence
Baseline `origin/goat2` e6b631af67 (2026-12-07). Observed by reading code at that commit:

- Allocator: no `#[global_allocator]` in any shipped crate (only the test
  `crates/goat2-thread-store/tests/seal_memory.rs`), so `goat2-host` uses the macOS system
  allocator and honours libmalloc's `MallocSpaceEfficient` / `MallocNanoZone` variables, which
  libmalloc reads once at process start, before `main`.
- launchd job: `render_plist` (`crates/goat2-host-service/src/service.rs`) writes
  `EnvironmentVariables` = PATH, GOAT2_HOST_OWNER, GOAT2_SERVICE_UNIT. `launchd.rs` `snapshot()`
  parses the installed plist and refuses it ("foreign or changed plist") unless it equals a fresh
  render, so a new env key alone would make every plist written by the previous build un-updatable
  and un-removable.
- Desktop-started host: `hostEnv` in `apps/desktop/src/main.ts` is `{...process.env, GOAT2_*}`.
  Whatever the host receives, its agent CLIs, terminals and setup scripts inherit.
- SQLite: about 20 open paths, no shared helper. No store sets `temp_store`, `mmap_size` or
  `cache_size` (rg over `crates/`). The read-heavy, rebuildable caches are the thread index
  (`goat2-thread-store/src/index.rs`), the search index (`goat2-host-search/src/search/mod.rs`,
  one write and one read connection) and the memory index (`goat2-memory/src/index.rs`).
- Electron 45.5 (`pnpm-workspace.yaml` catalog). The production renderer scheme is registered with
  `codeCache: true` (`apps/desktop/src/electron/ElectronProtocol.ts`); the main window's
  `webPreferences` set no `v8CacheOptions` (default `code`: cache only after V8's heat check).
- Main-process import graph (static relative imports from `apps/desktop/src/main.ts`): 153 modules,
  2.15 MB of source. Modules loaded only through one top-level import: `preview/Manager.ts` 43
  files / 749 KB, `updates/desktopUpdateBackend.ts` 18 / 225 KB, `screen/ScreenRelay.ts` 5 /
  156 KB, `passkeys/PasskeyBridgeServer.ts` 3 / 98 KB, `permissions/showPermissionGuide.ts` 4 /
  34 KB. All of them except the permission guide are constructed at top level during startup.

## Decisions
1. Host allocator (macOS only). Both launchers that start a host on macOS (the launchd plist and the
   desktop's host spawn) set `MallocSpaceEfficient=1` and `MallocNanoZone=0`, plus
   `GOAT2_HOST_MALLOC_ENV` naming the keys GOAT added. The desktop adds them to the copy of
   `hostEnv` each host spawn gets (`HostSupervisor` `prepareSpawnEnv`), never to `hostEnv`
   itself, which the external editor launcher also reads (code review r1 P2). It adds a key only
   when the inherited environment does not set it, so a person's own value wins and is not listed. At the top
   of `main`, single-threaded and before any child or runtime, the host removes the listed keys
   (allow-list of the two names) and the marker, so children see the environment the person had.
   The service plist always lists both keys because its environment is GOAT's alone.
2. Upgrade safety. `snapshot()` accepts either the current render or the previous render (same
   spec without the allocator keys) as owned. The next install or update rewrites it to the current
   render, so an existing service converges without manual steps. A `--no-start` install under a
   loaded job (the server installer's registration step) treats the previous render as unchanged:
   it rewrites the file without touching the loaded job, which picks the settings up at its next
   load (plan audit P2). Any other difference is still refused. `verify_loaded` checks only the
   two service markers and needs no change.
3. Electron main process allocator: not changed. Chromium processes route malloc through
   PartitionAlloc on macOS, and the main process reads its environment before `main.ts` runs, so a
   variable set there could only reach child processes; the bundle-wide alternative
   (`LSEnvironment`) would also reach every helper process. No measurable gain for the risk.
4. SQLite. The thread index and both search connections get `temp_store = MEMORY` (sorts and
   temp b-trees for FTS ranking and card queries stay in memory instead of temp files) and
   `mmap_size = 64 MiB` (reads come from the OS page cache without a copy into the SQLite heap
   cache; clean mapped pages do not count in macOS's process footprint and are shared between the
   search write and read connections). Both files live in the data dir and are rebuilt from the
   thread logs. The memory index gets `temp_store = MEMORY` only: its file can be removed or
   replaced from outside and `refresh_health` must be able to report that, while a mapped read of
   a file truncated underneath ends the whole host with SIGBUS (plan audit P2). `cache_size` stays
   at SQLite's default (2 MiB per connection): raising it costs heap per connection and mapped reads
   bypass it. Stores holding unrecoverable data (mailbox, scheduled tasks, MCP keys, Slack, gateway,
   artifacts) are unchanged. Windows: SQLite unmaps before it truncates (incremental vacuum), so
   mapping is supported there.
5. Electron renderer: main window `webPreferences.v8CacheOptions = "bypassHeatCheck"`, so the
   first launch already writes code cache for the app bundle served from the code-cache-enabled
   scheme. Guest `<webview>` and preview windows keep the default (third-party pages).
6. Main-process lazy imports: not changed in this slice. The heavy modules above run at top level
   during startup (window manager, update backend, screen relay); deferring them means reordering
   startup. The permission guide (34 KB) is the one clean candidate but saves too little to justify
   making its synchronous close path asynchronous. A later slice with a startup trace should judge
   Node's compile cache (`module.enableCompileCache`, needs a bootstrap entry before `main.js`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_r4_mem_rss3_runtime_sqlite_electron | R4-MEM-RSS-3 lane | this entry | one commit on origin/goat2, handed over as a bundle for PR open (2026-12-08) |

## Verification Proofs
Plan audit: Codex gpt-6.1-terra xhigh, 2 P2 (loaded `--no-start` install with the previous plist;
SIGBUS risk on the externally mutable memory index), both fixed (decisions 2 and 4). Code review r1:
Codex gpt-6.1-terra xhigh on 27859ee790, no P0/P1; P2 (editor launcher read the allocator settings
through `hostEnv`) fixed with `prepareSpawnEnv` and a fake-host test; P3 (memo) fixed.

Rebased onto `origin/goat2` e2769af4fa (one conflict in `crates/goat2-host/src/main.rs`: the new
`ELECTRON_RUN_AS_NODE` scrub and the allocator scrub both stay, before the runtime). Re-run there.

Linux x86_64 lane machine, final tree:
- `cargo test -p goat2-host-service -p goat2-thread-store -p goat2-host-search -p goat2-memory`
  -> exit 0 (host-service 444 passed / 1 ignored, host-search 70 / 1 ignored, memory 61 + integration
  suites, thread-store 57 + integration suites, 0 failed).
- `cargo fmt --all --check` -> ok; `cargo clippy -p <the four crates> --tests --no-deps -- -D warnings`
  -> exit 0; `cargo check -p goat2-host --bins` -> exit 0.
- `pnpm --filter @goat2/desktop typecheck` -> exit 0; `pnpm test` in apps/desktop -> 1141 tests,
  1136 pass, 0 fail, 5 skipped (pre-existing platform skips).
- `pnpm check:ratchets` -> exit 0; `node scripts/check-discipline.ts` -> 0 findings;
  `python3 scripts/check-layers.py --manifests` -> ok, 49 crates, 0 violations.

macOS arm64 lane machine (review worktree at e6b631af67 plus the crates diff, restored afterwards):
- `cargo test -p goat2-host-service` -> 408 passed / 1 ignored, 0 failed, including
  `launchd::manager::tests::previous_render_is_owned_and_converges_without_touching_the_loaded_job`
  and `service::tests::plist_escapes_values_and_sets_service_environment`.
- `cargo test -p goat2-thread-store -p goat2-host-search -p goat2-memory` -> exit 0.
- `cargo clippy -p <the four crates> --tests --no-deps -- -D warnings` -> exit 0;
  `cargo check -p goat2-host --bins` -> exit 0.

NOT RUN: macOS RSS / footprint before-after of a service-owned and an app-owned host; launch-time
measurement of the renderer code cache; packaged-app run; Windows SQLite run (no Windows lane
machine used); full CI (`scripts/ci-full.sh`).

## Open Gaps
- macOS RSS before/after for a service-owned and an app-owned host (needs a macOS machine).
- Compile cache for the Electron main process (decision 6).
