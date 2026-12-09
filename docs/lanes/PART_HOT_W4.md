# PART HOT Wave 4 · Inner domains, the limits of a further host-core split, the forge-helper v1 copy and the web v1 seam

Post-W3 architecture stage of [PART_HOT.md](PART_HOT.md). Wave 1 moved feature modules out of `goat2-host`, Wave 2
([PART_HOT_W2.md](PART_HOT_W2.md)) split core, ws, mcp and cli behind ports, and W3 split every production file above 5,000
lines (devlogs `docs/design/devlog/2026-12-0[78]-part-hot-w3-*.md`). What is left is two kinds of drag: the shared
state struct `Inner` in `goat2-host-core`, and two TypeScript copies of GOAT 1 code. This file measures both, says which
fixes pay and by how much, and orders the work into lanes. It is a design: nothing here has landed.

State: **design, docs only**. Every lane reads `AGENTS.md`, `docs/lanes/PART1.md`, `docs/lanes/PART_HOT.md` and this file.

Base of every number: `origin/goat2` `9a3113c5b500b69e0b54ca47ab3b099c8b71bff1` (2026-12-09 03:27 KST). Paths are
relative to `crates/goat2-host-core/src/` unless they start with `crates/`, `apps/`, `packages/`, `docs/` or `scripts/`.
The counts come from [PART_HOT_W4_measure.py](PART_HOT_W4_measure.py) (python3 stdlib plus `rg`), with one subcommand per
section. It is lexical like `PART_HOT_W2_graph.py`: test files and a trailing `#[cfg(test)] mod` block are dropped, macros
and aliases are not resolved, and the domain tags are a judgement written in the script. Two read-only research passes
(Grok 4.7) produced the same field, lock, forge and seam counts by other methods; where their method differs the difference
is stated next to the number.

## 0. Go / no-go

| Item | Decision | Measured now | Honest target | What it buys |
|---|---|---|---|---|
| A0. Facade stops reading `Inner` fields, then narrow them | **Go** | `Host.inner` and 91 of 156 fields are `pub` (`core/mod.rs:1046`, `:702`); the `goat2-host` facade reads 11 of them at 15 sites in `crates/goat2-host/src/server.rs` and its tests read 14 at 62 sites | `Host` methods for those reads, then every field `pub(crate)` or private; `Host.inner` stays `pub` | the compiler, not review, keeps the facade off `Inner` |
| A1-A8. Stage A: domain sub-structs inside `Inner` | **Go, serial** | 156 top-level fields, 61 of them a `Mutex`/`RwLock` | 61 top-level fields (53 flat run, engine and lifecycle fields + 8 domain handles) | domain-local locks become private to their module; 0 s compile change |
| B0. host-core dependency hygiene | **Go** | 40 internal `[dependencies]`; 4 have no production use | 36 | smaller manifest, honest graph; no measurable build change |
| B1. Stage B: move Host-free leaves below host-core | **Go, small** | 171,232 production lines; about 7.6k movable without a port | about 164k (-4.5%) | estimate 2-3 s less per host-core edit; those modules' tests run without host-core |
| B2. bot or mcp out of host-core behind ports | **No-go in W4** | bot 18,222 lines, 359 inbound refs; mcp 34,676 lines, 57 of 60 files name `Host` | design first (§4.4) | the only split that would cut host-core rebuilds by a large share |
| F. Drop the `apps/forge-helper/v1` copy | **Go, 3 stages** | 315 files, 3.9 MB, 86,709 lines; 266 of 314 byte-identical to `packages/v1` | 0 copied files; one v1 pin | 266 duplicate files and a second pin gone; typecheck time about the same |
| W. Close the web v1 seam leaks | **Go** | 53 GOAT 2 files import `src/v1` internals (34 production); 10 lifted files import GOAT 2 code (4 production) | 0 production leaks; CSS entry and two documented lift mirrors allow-listed | the `@v1/surfaces` rule in `apps/web/tsconfig.json:8` becomes true |
| R. Ratchets for all of the above | **Go, first** | none exist | ceilings at today's counts | no regression while the slices land |

## 1. `Inner` and `Host` today

`python3 docs/lanes/PART_HOT_W4_measure.py inner`

`Host` is one field, `pub inner: Arc<Inner>` (`core/mod.rs:1045-1046`). `Inner` runs from `core/mod.rs:702` to its last
field at `:1015` and has **156 fields** (two are `#[cfg(test)]`: `merge_shutdown` and `adoption_done`). 61 field types are a
`Mutex` or `RwLock` (57 `std::sync::Mutex`, 4 `tokio::sync::Mutex`: `bot_reconcile_lock`, `pr_watch_lock`,
`computer_use_control_lock`, `shutdown_lock`). Counting `OnceLock`, atomics, `Notify`, `watch`, `broadcast`, `mpsc` and the
one `Semaphore` as well, 94 fields hold a sync primitive. Service handles (`Arc<ForgeHost>`, `Arc<MemoryService>`, ...) hold
more locks inside; those are not in the 61.

Growth since W2 (`PART_HOT_W2.md:122`, 108 fields at `513b52078b8`): 50 fields added, 2 removed (`remote_update`,
`remote_update_executor`, `7fc45fb11ca`), net +48. Mutex fields went from 40 to 61 (22 added, one removed: `remote_update_executor`); the 22 added mutexes are mostly the
disk/pressure feed, the PR watch state, the computer-use stop clock and wait promotion. Visibility also widened: at W2 both
`Inner` and `Host.inner` were `pub(crate)`; now both are `pub`. Fields: 91 `pub`, 27 `pub(crate)`, 38 private. The only crate that depends on host-core, the `goat2-host` facade, reads 11
`pub` fields at 15 production sites, all in `crates/goat2-host/src/server.rs` (from `:698`: `remote_links`, `control_plane`,
`sched`, `identity_alerts`, `pen_links`, `lan`, `settings`, `diagnostics`, `assets`, `uploads`, `ephemeral_scripts`), and its tests
read 14 fields at 62 sites in 12 files (`PART_HOT_W4_measure.py inner` prints both lists).

### 1.1 Fields by domain

| Domain | Fields | Mutex/RwLock | Examples (line in `core/mod.rs`) |
|---|---|---|---|
| Runs (threads, cards, commands, waits, children) | 25 | 18 | `store` 716, `live` 803, `actors` 804, `runtime` 805, `waiters` 839, `dedupe` 881, `in_flight` 887, `publish_order` 1008 |
| Forge (worktree, checkpoints, projects, PR watch) | 18 | 8 | `worktree_snapshots` 715, `checkpoints` 906, `forge` 908, `pr_watch_lock` 909 to `pr_watch_flushing` 916, `projects` 939 |
| Mesh (Pen, remote links, fleet, SSH, phones) | 18 | 4 | `remote_links` 763, `control_plane` 767, `pen_links` 771, `remote_dispatch` 775, `phones` 790, `lan` 946 |
| Lifecycle (options, scheduler, update, shutdown) | 14 | 6 | `opts` 704, `sched` 738, `auto_update` 793, `shutting_down` 862, `tasks` 997, `shutdown_lock` 1000 |
| Pressure (disk and machine readings) | 14 | 7 | `pressure` 739 to `pressure_feed` 753 |
| Screen (screen, browser, cursor, devices, computer use) | 14 | 2 | `screen` 819, `tab_port` 835, `devices` 897, `cursor` 903, `computer_use_state` 948 |
| Engines (sessions, providers, settings) | 14 | 5 | `sessions` 857, `starting` 868, `retiring_engines` 875, `providers` 936, `settings` 944 |
| MCP (grants, code mode, mailboxes, keys) | 13 | 5 | `tokens` 815, `code_mode_probes` 827, `reply_inbox` 923, `external_mailboxes` 926, `keys` 1011 |
| Secrets (secrets, auth, memory) | 11 | 2 | `client_tokens` 816, `approval_values` 838, `secret_requests` 968, `memory` 984 |
| Files (artifacts, assets, terminals) | 9 | 1 | `artifacts` 719, `artifact_write_order` 728, `terminals` 895, `assets` 918 |
| Bot (bots, inbox, scheduled tasks, Slack) | 6 | 3 | `bots` 877, `bot` 878, `inbox_feed` 880, `slack` 974, `scheduled_tasks` 988 |

The Grok pass grouped the same 156 fields with a coarser Process bucket and a separate Settings bucket (Runs 31, Mesh 26,
Process 19); totals and the 61 match. Moving a field between neighbouring buckets changes nothing below except row labels.

### 1.2 Who touches which domain

`python3 docs/lanes/PART_HOT_W4_measure.py couple`

189 production files name an `Inner` field (1,729 `inner.<field>` sites; with tests the crate has 2,397 lines containing `inner.`).
55 files touch one domain, 58 two, 39 three, and 37 four or more. 43 of the 44 files with an `impl Host` block touch `Inner`
(`core/folder_status.rs` does not). Uses per domain: Runs 499, Lifecycle 340, Engines 173, Mesh 151, Secrets 128, Forge 122,
Bot 107, Screen 89, Files 58, MCP 35, Pressure 27.

The hubs are the files every lane edits: `core/commands.rs` and `core/host_lifecycle.rs` (10 domains each),
`core/host_services.rs` (9), `core/host_background.rs` and `core/mcp_ops.rs` (8), `core/host_publish.rs`,
`core/actor/permit.rs` and `core/commands/execute_8_9_14.rs` (7). These are wiring and dispatch: a domain split leaves
them as hubs, now naming `inner.mesh.x` instead of `inner.x`. The clean clusters are the Pressure fields (`core/host_pressure.rs`
holds 26 of their 27 uses), the PR watch fields (`core/pr_watch*.rs`), the computer-use fields (`core/commands/computer_use.rs`)
and the secret request fields (`core/host_publish.rs`, `core/actor/begin_run_helpers.rs`).

### 1.3 Locks

`python3 docs/lanes/PART_HOT_W4_measure.py locks`

Documented orders (the code's own comments, the only orders that are known to be intended):

- `core/host_publish.rs:385`: `pr_watch_lock` -> `publish_order(id)` -> `approval_values` -> `forge.thread_prs_save_lock` -> `store` -> `runtime`/`pr_watch_cache`. One chain crosses Forge, Runs and Secrets.
- `core/commands/merge_back.rs:18`: `sessions` (the shutdown fence) -> `REFRESH_ADMISSION` (`core/commands/refresh.rs:7`) -> `dedupe` -> `in_flight`.
- `core/commands.rs:864`: `command_lock` -> `REFRESH_ADMISSION` -> `dedupe`/`in_flight`.
- `core/pr_watch.rs:773` and `:1166`: the caller's run fence, then `pr_watch_lock` (the reverse order deadlocks against `end_thread`).
- `mcp/remote_dispatch/unwatch.rs:47`: wake admission lock, then the caller's fence.
- `core/mod.rs:860`, `:865`: `shutting_down` and `starting` change under the `sessions` lock.

Functions that take two or more `Inner` locks (heuristic: `inner.<f>.lock()/read()/write()` inside one `fn` body, so a
lower bound that also counts locks taken one after the other): 133 functions take at least one, 17 take two or more, giving
36 lock pairs. **All 15 cross-domain pairs fall inside one cluster of 10 locks**: Runs `actors`, `live`, `runtime`,
`dedupe`, `in_flight`; Engines `sessions`, `starting`; Lifecycle `tasks`, `shutdown_lock`, `merge_tasks`. Every one is in
`core/host_lifecycle.rs`, `core/host_threads.rs`, `core/commands.rs` or `core/commands/merge_back.rs`. This is the
shutdown fence and command admission. No pair joins two of the other eight domains. The Grok pass, counting by the domains
of the files that call `.lock()` rather than by function, found 21 mutexes reached from files of more than one domain and 40
from one; it confirmed the same nests (`shutdown_lock` across shutdown, `sessions` then `starting`/`retiring_engines`,
`pressure_feed` then the disk mutexes, `command_lock` around `sessions`/`dedupe`/`in_flight`, `pr_watch_lock` then
`pr_watch_cache` (`core/host_publish.rs:396`, `:403`)). No global lock order is written down anywhere.

## 2. Stage A: domain sub-structs inside `Inner`

**What it is.** Group fields into structs such as `Inner.pressure: PressureState`, `Inner.mesh: MeshState`, each defined in
its own file next to the code that uses it, with the lock fields private to that module and methods on the sub-struct
instead of raw field access. `Host` keeps its methods (facade delegation); callers outside the domain call
`host.inner.mesh.pen_links()` or a `Host` method, never the lock.

**What stays flat.** The fence cluster of §1.3 (the 10 locks plus `shutting_down`, `start_seq`, `starts_settled`,
`retire_seq`, `retiring_engines`, `command_lock`, `publish_order`, `fences`, `change_fences` and the rest of Runs and
Engines). Splitting it would scatter a documented order across files; leaving it flat keeps every cross-domain lock pair in
one struct where one comment can state the order.

| Slice | Sub-struct | Fields out of `Inner` | Locks made module-private | `inner.` sites to rewrite (prod) | Files with the most uses |
|---|---|---|---|---|---|
| A1 | `pressure` | 14 | 7 | 27 | `core/host_pressure.rs` |
| A2 | `secrets` | 11 | 2 | 128 | `core/host_publish.rs`, `core/actor/permit.rs`, `core/host_services.rs`, `core/actor/begin_run_helpers.rs` |
| A3 | `screen` | 14 | 2 | 89 | `core/commands/computer_use.rs`, `thread_actions/mod.rs` |
| A4 | `mcp` | 13 | 5 | 35 | `core/mcp_ops.rs`, `core/commands.rs`, `core/actor/permit.rs` |
| A5 | `files` | 9 | 1 | 58 | `core/mcp_terminal.rs`, `artifacts.rs`, `mcp/remote_attachments.rs` |
| A6 | `mesh` | 18 | 4 | 151 | `core/commands.rs`, `mcp/remote_dispatch/peer_ui.rs`, `core/host_background.rs` |
| A7 | `bot` | 6 | 3 | 107 | `bot/guards.rs`, `bot/attention.rs`, `bot/alerts.rs` |
| A8 | `forge` (worktree, projects, PR watch) | 18 | 8 | 122 | `worktree/cleanup_run.rs`, `core/pr_watch.rs`, `core/pr_watch/reads.rs`, `projects/scripts.rs` |
| total | 8 handles | 103 | 32 | 717 | |

Before -> after, honestly:

- Top-level `Inner` fields: **156 -> 61** (156 - 103 + 8). The 53 flat fields are Runs 25, Engines 14 and Lifecycle 14.
  "About 10 domain handles" is not reachable without splitting the fence, which this design refuses.
- Locks a random file can reach: today all 61 mutex fields are visible crate-wide (and 91 fields are `pub`). After A1-A8, 32
  of them are private to their domain module and the compiler enforces it; 29 stay on `Inner` (the fence cluster and the
  remaining Runs/Engines/Lifecycle locks).
- Lock-order surface: unchanged in behaviour. What changes is that a cross-domain acquisition becomes visible as two calls
  into two sub-structs, so a reviewer sees it. No deadlock is fixed or introduced by moving a field.
- Build time: **about 0 s**. The code stays in the same crate and the frontend cost tracks lines, which do not change.
- Test setup: unchanged unless a slice also gives its sub-struct a constructor tests can use without a whole `Host` (A1,
  A6 and A7 are the ones where that pays; see §4.3).
- Churn: 717 production sites plus their tests. Each slice is mechanical, but every slice edits `core/mod.rs:702-1016` and
  the constructor at `core/host_open.rs:414`, so **A1-A8 land one at a time** (a train), never in parallel. A0 lands first.

Risks: a slice that turns `inner.x.lock()` into a sub-struct method that locks internally can change how long a guard is
held. Each slice keeps every guard's scope as it was (`git diff -M` shows moved lines only) and lists every function that
takes two locks before and after (`PART_HOT_W4_measure.py locks` must print the same pairs, renamed). No sub-struct may hold
a `Weak<Inner>` or call back into `Host` (that is a cycle in disguise); the `SecretRequests` service behind
`secret_requests` already keeps only `Weak<Inner>` (comment at `core/mod.rs:966-967`) and stays as it is.

## 3. Dependencies of `goat2-host-core`

`python3 docs/lanes/PART_HOT_W4_measure.py deps`

`crates/goat2-host-core/Cargo.toml` lists 40 internal `goat2-*` crates under `[dependencies]` (lines 23-104) and 17 under
`[dev-dependencies]` (from line 111); `goat2-host-ports` lists 26. Only the `goat2-host` facade depends on host-core
(`crates/goat2-host/Cargo.toml:94`), so a host-core edit rebuilds host-core, the facade and its three bins.

Four `[dependencies]` have no production use in `src/`: `goat2-engine-claude` and `goat2-engine-codex` (only
`terminal/tui_tests.rs:117`, `:124`), `goat2-host-api` (only `mcp/remote_dispatch_brain_tests.rs:1001`) and
`goat2-host-checkpoint` (`checkpoint/mod.rs` re-exports `goat2_host_ports::checkpoint::*`). B0 moves the first three to
`[dev-dependencies]` and drops the fourth, 40 -> 36, after `cargo check -p goat2-host-core --all-targets` and
`cargo tree -e features` show no feature that one of them was turning on for a sibling.

Most remaining feature-crate dependencies (`goat2-host-forge`, `-cua`, `-terminal`, `-device`, `-skills`, `-speech`,
`-search`, `-secrets`, `-diagnostics`, `-projects`) are named from one host-core module only, mostly a thin re-export
(`device.rs`, `skills.rs`, `speech.rs` 3 lines, `forge.rs` 9; `diagnostics/mod.rs` is 568). They stay: `Inner`'s field types come from them. Stage A and Stage B do not
change this count beyond B0; a smaller number needs §4.4.

## 4. Stage B: what can leave host-core, and what it buys

`python3 docs/lanes/PART_HOT_W4_measure.py modules`

host-core `src/` has 171,232 production lines in 328 files and 112,918 test lines (inline test modules and `*_tests.rs`).
Production lines by module: core 67,334, mcp 34,676, bot 18,222, worktree 9,949, control 7,359, thread_actions 4,761,
channels 4,475, appearance 3,976, scheduled_tasks 3,507, cua 3,181, ws 2,719, projects 2,475, everything else under 1,100.

### 4.1 The upper bound

Every module above 1,000 lines is named from `core` (`Inner` holds its type), so whatever leaves becomes a crate **below**
host-core: host-core still depends on it. Of the 171,004 production lines in files of 20 or more lines, only **17,183 (10%)**
sit in files that name none of `Host`, `Inner`, `crate::core`, `crate::mcp` or `crate::bot`. That is the ceiling for a
split without new ports, and most of it is helper files spread inside `core/` (5,821) and `mcp/` (1,208).

### 4.2 Candidates (B1)

| Module | Prod lines | In files naming Host/core | Inbound refs (from) | Destination | Verdict |
|---|---|---|---|---|---|
| `appearance` | 3,976 | 933 | 8 (core) | new `goat2-host-appearance` (L2); the MCP/Host glue stays | go |
| `cua` (left in core) | 3,181 | 783 | 45 (core 36, mcp 8, lifecycle 1) | `goat2-host-cua`, which already exists | go for the 2,398 free lines |
| `gate_log` | 854 | 0 | 6 (cua 5, core 1) | `goat2-host-kit` or `goat2-host-cua` | go |
| `code_join`, `identity`, `tailnet` | 971 | 0 | 31 (core, control, code_join) | `goat2-host-mesh` (L3) | go |
| `git_text_history`, `text_generation_route` | 369 | 0 | 7 (git_text, thread_actions) | `goat2-host-worktree` | go |
| `channels` | 4,475 | 4,159 (`channels/slack_runtime*.rs`) | 7 | none | no: it is Host glue |
| `scheduled_tasks` | 3,507 | 3,195 (`runner.rs`, `gate.rs`, `quiet.rs`) | 33 | none | no |
| `bot`, `mcp`, `worktree`, `control`, `thread_actions` | 74,967 | 71,638 | bot 359, mcp 236, worktree 203, control 81, thread_actions 69 | none in W4 | no (§4.4) |

B1 total: about **7.6k lines** leave host-core (171k -> about 164k, -4.5%).

### 4.3 Build and test effect (estimates, not measurements)

No timing was run for this design (`NOT RUN` below). The only measured rate is W2's: 98.8 s for 291k non-test lines on a
loaded juns-macbook-pro, about 0.34 s per 1k lines of whole-lib time, frontend plus codegen (`PART_HOT_W2.md:152`, `:159`). With that rate:

- A host-core edit today: about 58 s for the host-core lib plus the facade and bins. Stage A: unchanged. B1: about 2.6 s
  less (7.6k x 0.34). An edit inside a moved module still rebuilds host-core, so it gets no faster.
- Tests are the larger gain. 988 of host-core's 1,485 test functions (67%) sit in the 88 files that build a whole `Host`
  (`Host::open*`, `test_support::start_thread*`; `PART_HOT_W4_measure.py tests`). By module: core 306 of 481, bot 268 of
  316, mcp 99 of 214, worktree 65 of 77, scheduled_tasks 39 of 46, control 31 of 32, appearance 2 of 26. The tests of the
  moved appearance, gate_log and mesh-helper files then run with `cargo test -p <crate>`, without compiling host-core's
  test binary. Stage A sub-structs with their own constructors (A1 pressure, A6 mesh, A7 bot) let new tests skip
  `Host::open`; existing tests are not rewritten by W4.

### 4.4 What a real cut would take (not W4)

Only bot (18,222 production + 20,173 test lines) or mcp (34,676 + 17,650) is big enough to change host-core rebuild time by
a large share, and both would have to leave **upward**, the way W2 moved ws and mcp: depend on `goat2-host-ports` traits,
not on host-core, with the facade wiring the implementation. Measured obstacles: bot has 359 inbound `crate::bot` refs (308
from core) and 77 outbound `crate::core` refs, and 268 of its 316 tests build a whole `Host`; mcp has 57 of 60 files naming
`Host`. That is a W2-sized design with its own review, after Stage A has made the bot and mesh state reachable through
sub-structs. Until then: no new crate for bot or mcp.

### 4.5 What stays in host-core

`Inner` and `Host`, the fence cluster, `core/commands*`, `core/actor/*`, `core/host_*.rs`, bot, mcp, control,
thread_actions, worktree glue, scheduled_tasks, channels glue. Traps for any extraction: a crate below host-core may not name
`Host` (PART_HOT §3 layering; `scripts/check-layers.py`), a trait it needs goes in `goat2-host-ports` (L4) only when the
trait has no host-core type in its signature, and test hooks follow PART_HOT §6 (`cfg(any(test, feature = "test-support"))`).

## 5. `apps/forge-helper/v1`

`python3 docs/lanes/PART_HOT_W4_measure.py forge`

### 5.1 Measured

`apps/forge-helper/v1` holds 315 files (`du -sk` 3,900 KB, 86,709 lines; 80,309 in `.ts`/`.tsx`): `manifest.json` and
314 files under `v1/packages/` (shared 13, source-control-azure-devops 31, -bitbucket 20, -core 19, -cursor-origin 11,
-forgejo 23, -gitcafe 18, -github 109, -gitlab 68, -testing 2). 114 are `*.test.ts`; 123 manifest entries are `testOnly`.
The manifest pins GOAT 1 `25cd07b7ba54` (`apps/forge-helper/scripts/check-v1.ts:12`) and records each file as `verbatim`
(266), `adapted` (29) or `bridge` (19).

Against `packages/v1/<pkg>/`: **266 files are byte-identical**, 29 adapted files differ by 2,040 changed lines, 19 bridge
files differ by 2,650 lines, and no file exists only in the helper. The helper's own `.ts` code (`src/`, `test/`) is 20,248 lines.

### 5.2 Why the copy exists

1. **Two lifts on one day.** The forge lane landed the helper's own pinned lift on 2026-11-30 (`858bd039b13`, pin
   `25cd07b7`); the mobile lane created `packages/v1/*` the same day (`c8e1ace3556`, pin `916b5ccc1b2`, which is
   `V1_REF` at `scripts/v1-lift.py:22`). Web moved onto `packages/v1` on 2026-12-08 (#4475, #4490); the helper never did.
   `scripts/v1-lift.py` does not know the helper (no `forge-helper` string in it); the helper checks itself with
   `apps/forge-helper/scripts/check-v1.ts` (218 lines) against its own manifest.
2. **The adaptations are live GOAT 2 behaviour.** The 29 adapted files carry the forge rate-limit, quota and credential
   work (largest diffs: `source-control-cursor-origin/src/server/OriginPullRequestProvider.ts` 348 lines,
   `source-control-github/src/server/GitHubRequestPolicy.ts` 266, `OriginCli.ts` 166, `gitHubGraphQlClient.ts` 135), still
   changing (`f6e213dcfa9` #4528, `7f9258781a9` #4591 on 2026-12-08).
3. **Relative imports pin the whole tree.** 44 production verbatim files import an adapted or bridge sibling by relative
   path (82 imports; e.g. `source-control-bitbucket/src/server/driver.ts:10` -> `./BitbucketApi.ts`). An alias map
   (`apps/forge-helper/src/v1Aliases.ts`, which already reuses `apps/web/src/v1/aliases.json` at line 7) redirects package
   specifiers, not `./` imports, so to swap 48 files the lane copied all 314.

Not a cause: workspace resolution. `packages/v1/*` is in `pnpm-workspace.yaml:4`, `@goat/source-control-github` exports
`./server/driver` (`packages/v1/source-control-github/package.json`), the helper's test script already loads
`packages/v1/shared/src/testing/gitEnv.setup.ts` (`apps/forge-helper/package.json:15`), and the workspace catalog pins
`@effect/platform-node` 4.1.2 (`pnpm-workspace.yaml:33`, under `catalog:` at `:10`), the same version the helper pins. Nothing else consumes the
server side of `packages/v1/source-control-*` (the only other mentions are a comment at
`packages/goat2-client/src/pullRequestWire.ts:47` and a diff string in a mobile test fixture).

### 5.3 Plan

| Stage | Change | Files | Proof |
|---|---|---|---|
| F1 | Move the 29 adapted files (all under `src/server/`) into `packages/v1/source-control-*/src/server`, recorded as `adapted:` lines with SHA-256 pins in a new `scripts/v1-lift.d/forge_helper.txt` (`scripts/v1-lift.py` loads every `v1-lift.d/*.txt`), so `v1-lift.py --check` owns them. Rebase them from pin `25cd07b7` onto `916b5ccc` first; diff each against GOAT 1 at both pins. The 19 bridge files are two-line re-exports of the `packages/v1/*/src/shared/` modules themselves (e.g. `apps/forge-helper/v1/packages/source-control-core/src/shared/definition.ts`); they must not be copied anywhere and simply disappear with the copy in F2. | `packages/v1/source-control-*/src/server`, `scripts/v1-lift.d/forge_helper.txt` | `python3 scripts/v1-lift.py --check`; `pnpm --filter @goat/source-control-github test` (and siblings) |
| F2 | Point the helper at the workspace packages: `@goat/source-control-*` and `@goat/shared` as `workspace:*` devDependencies (Vite bundles them; `ssr.external` keeps only effect, platform-node, diff and Node built-ins), aliases to `packages/v1`, regenerated `tsconfig.v1.json` paths (750 lines today). Delete `apps/forge-helper/v1/`. Retire `check-v1.ts` or shrink it to "no file under `v1/`". | `apps/forge-helper/**` only | `pnpm --filter @goat2/forge-helper typecheck test smoke`; `bash scripts/stage-forge-helper.sh <scratch>` still finds one effect copy (`scripts/stage-forge-helper.sh:43-46`) |
| F3 | Ratchet `forge-helper-v1-files` from 315 to 0 (§7). | `scripts/ratchets.json` via `--lower` | `pnpm check:ratchets` |

Gains, honestly: 315 files (86,709 lines) leave the repo, one v1 pin instead of two, 266 duplicated files can no longer
drift, and `check-v1.ts`'s 314-entry manifest goes away. Typecheck and test time stay about the same: `tsc` still checks
the same sources, now reached through `packages/v1`, and CI runs the helper only through `pnpm -r typecheck` in the fast TS
job (`.github/workflows/ci.yml:3`; no job names the helper's tests, which is itself a gap F2 should close).

Risks: F1 changes server code in `packages/v1` (only `src/server/` folders, which neither web nor mobile imports; the
`src/shared/` modules that `packages/v1/client-runtime/src/threadPullRequests.ts:1` and the web seam import stay untouched,
and `pnpm -r typecheck` covers both); the pin rebase can surface upstream changes between
`25cd07b7` and `916b5ccc` in files the helper keeps verbatim (diff all 266 at both pins before F1, `NOT RUN` today);
packaging must still produce one `dist/main.js` with no `@goat/` import left (`apps/forge-helper/vite.config.ts` already
fails the build on one) and the Windows installed-helper check in `.github/workflows/goat2-release.yml:1270` must pass on
the next release run.

## 6. `apps/web/src/v1` seam

`python3 docs/lanes/PART_HOT_W4_measure.py seam`

The rule: GOAT 2 code reaches the lifted tree only through `@v1/surfaces` and `@v1/hint-tooltip`, and `src/v1` is outside
the main project (`apps/web/tsconfig.json:5`, `:8-9`). `src/v1/seam/` is the adapter and may import GOAT 2 code; the lifted
files outside `seam/` should not. No ratchet counts any of this (`scripts/ratchets.json` has no v1 key;
`scripts/check-ratchets.ts:67-74` audits a different seam).

Measured (`.ts`/`.tsx` import statements; `apps/web/src/v1` has 2,343 files; its 2,294 `.ts`/`.tsx` files hold 447,276 lines):

- **Inward**, GOAT 2 files importing `src/v1` internals by path: 59 imports in 53 files, 34 of them production. The Grok
  classifier, which also reads CSS `@import`, `import.meta.glob` and type-position `import()`, finds 62 in 54.
- **Outward**, lifted non-seam files importing GOAT 2 code: 19 imports in 10 files, 4 production (Grok: 24 in 13, adding the
  three pdfjs globs and two ghostty `?raw` imports).
- The "about 12 files" figure is the solar icon barrel: exactly 12 production files import
  `../v1/components/solar/index.tsx` and nothing else from `src/v1` (`auth/CloudAuthGate.tsx:11`,
  `fleet/RemoteMcpConnectBand.tsx:9`, `fleet/TailscaleProxyRoutingSection.tsx:6`, `hosted/AllHostsOfflineScreen.tsx:6`,
  `hosted/HostedConnectionPill.tsx:4`, `hosted/MobileHandoffBanner.tsx:6`, `hosted/MobileLiteWorkspace.tsx:6`,
  `onboarding/OnboardingIdentity.tsx:9`, `settings/AccountSettingsPage.tsx:27`, `settings/AccountSignInSheet.tsx:6`,
  `settings/GithubAppSignInCard.tsx:10`, `settings/SettingsNav.tsx:5`, all under `apps/web/src/`).
- The seam itself imports GOAT 2 code from 776 files (Grok: 803 with tests and CSS). That is its job and is not counted.

Slices (paths under `apps/web/src/`). New narrow entries edit `apps/web/tsconfig.json:5` and `apps/web/vite-plugin-v1.ts:84-85`,
so **W1 adds every new entry in one PR** and the rest only change call sites:

| Slice | Closes | Change |
|---|---|---|
| W1 | entries | add `@v1/solar`, `@v1/rail-prefs`, `@v1/ui-helpers` (observeResize, visibleAnimation, previewActionBus, previewFocus) as typed narrow entries shaped like `@v1/hint-tooltip` |
| W2 | 12 solar files | import from `@v1/solar` |
| W3 | type paths | `providers/context.tsx:6`, `providers/hostProviderPort.ts:6` and two tests use `import type` from `@v1/surfaces` (same types file) |
| W4 | rail and helpers | `ui-state/uiState.ts:4` -> `@v1/rail-prefs` (it must not import `@v1/surfaces`: 52 seam imports of uiState); `bot-home/BotPanelDock.tsx:10`, `bot-home/SplitThreadLayout.tsx:4`, `popup/AnchoredPopup.tsx:9`, `bot-home/VisibleSpin.tsx:5`, `ui-state/shortcuts.ts:7` -> `@v1/ui-helpers` |
| W5 | forge port types | declare `PrActionScope` and `MilestoneCandidates` beside the host forge types and let `v1/seam/goat2/forge/forgePrActionsPort.ts` import them (`host/client/forge.ts:209`, `:214`, `host/demoPullRequests.ts:49`, `host/fake-host/types.ts:61`) |
| W6 | single callers | re-export through `@v1/surfaces` or a narrow entry: `app/Workspace.tsx:6`, `threads/ThreadMode.tsx:53`, `threads/thread-mode/ThreadColumn.tsx:47`, `threads/settledLines.tsx:5`, `threads/PressureHoldBanner.tsx:6`, `bot-home/BotModelDock.tsx:35`, `settings/ComputerUseCursorSettingsCard.tsx:18-19`, `settings/ComputerUseSettingsPage.tsx:19`, `settings/projects/AddProjectCard.tsx:6`; `agents/AgentDetail.tsx:11` takes navigation from GOAT 2 instead of the v1 `tanstack-react-router` shim |
| W7 | outward, lift side | `v1/components/pullRequest/PullRequestCodeTab.tsx:45` and `PullRequestMarkdown.tsx:13` switch their `useWebT` import from `../../../i18n/index` to `~/seam/goat2/forge/webI18n`, which already re-exports it (pins `scripts/v1-lift.d/pr_panel.txt:5`, `:18`); move `v1/components/PublishRepositoryDialog.tsx` (not a lift: no `v1-lift.d` line) under `v1/seam/goat2/forge/`; move the six lift-tree tests that import `host/`, `i18n`, `env.d.ts` or `ProjectIconBadge` under `seam/` |
| allow-list | — | the v1 stylesheets `v1/index.css` and `v1/seam/v1-entry.css` as import targets (`main.tsx:5-6` and the browser tests that render v1 surfaces load them), `v1/i18n/locales.ts:1` (`gt.config.json` mirror, `scripts/v1-lift.d/i18n.txt:3`), `v1/components/files/pdf/pdfEngine.ts:11-21` (pdfjs globs) |

Found on the way: `v1/terminal/ghostty/keyCodes.test.ts:2` and `runtimeAbi.test.ts:5` import
`../../../../../native/libghostty-vt/...`, which resolves to `apps/native/`, a folder that does not exist (the file is at
`native/libghostty-vt/`, one more `../`). They import `vite-plus/test`, so they are probably not run in GOAT 2; W7 fixes the
path or records why the test stays dormant.

## 7. Ratchets (lane R, lands first)

Ceilings at today's counts in `scripts/ratchets.json`, counters in `scripts/lib/ratchets.ts`. The check fails only above a
ceiling; the desk runs `node scripts/check-ratchets.ts --lower` after each train (`scripts/check-ratchets.ts:6`), so
slices never edit `ratchets.json` and never conflict on it.

| Id | Counts | Ceiling now | After W4 |
|---|---|---|---|
| `host-core-inner-fields` | fields of `pub struct Inner` in `crates/goat2-host-core/src/core/mod.rs` | 156 | 61 |
| `host-core-inner-locks` | those fields whose type names `Mutex<` or `RwLock<` | 61 | 29 |
| `host-core-inner-pub-fields` | those fields declared `pub` (not `pub(crate)`) | 91 | 0 once A0 has moved the facade onto methods |
| `host-core-internal-deps` | `goat2-*` keys under `[dependencies]` of `crates/goat2-host-core/Cargo.toml` | 40 | 36 |
| `host-core-src-lines` | production lines in `crates/goat2-host-core/src` (the W2 `goat2-host-src-lines` rule, one crate down) | 171,232 (recount with the ratchet's own rule) | about 164k |
| `forge-helper-v1-files` | files under `apps/forge-helper/v1` | 315 | 0 |
| `web-v1-inward-imports` | GOAT 2 files under `apps/web/src` importing `src/v1` by path, minus imports of the two v1 stylesheets | 52 | 0 |
| `web-v1-lift-outward-imports` | non-seam `src/v1` files importing `apps/web/src` outside v1, minus the allow-list (`v1/i18n/locales.ts`) | 9 | 0 |

The ratchet code must use one counting rule and the PR states the value it measured; if it differs from this table the PR
says why (the table's rule is `PART_HOT_W4_measure.py`).

## 8. Lanes

Every lane: C2 (A0-A8, B0, B1, F2, W1-W7) or C3 (F1: shared packages) per the goat-discipline skill; no behaviour change;
`git diff -M90%` shows moves; the PR lists every gate it ran and `NOT RUN:` for the rest. Lanes with zero file overlap can
run at the same time; the column "after" is the only ordering.

| Lane | Owns | After | Gate |
|---|---|---|---|
| R | `scripts/ratchets.json`, `scripts/lib/ratchets.ts` | — | `pnpm check:ratchets` |
| A0 | `Host` accessor methods for the 11 fields `server.rs` reads and the 14 its tests read (a new `core/facade_access.rs`), `crates/goat2-host/src/server.rs`, the 12 facade test files, then field visibility in `core/mod.rs:702-1016` (`Host.inner` at `:1046` stays `pub`) | R | `cargo check --workspace --all-targets --locked`, `cargo test -p goat2-host` |
| A1 ... A8 | one sub-struct each: `core/mod.rs`, `core/host_open.rs:414`, the domain's files (§2 table) | A0, then strictly one after another | fmt, clippy `-D warnings` on host-core and goat2-host, `cargo test -p goat2-host-core`, `cargo test -p goat2-host`, the `locks` pair list unchanged apart from renames |
| B0 | `crates/goat2-host-core/Cargo.toml` | — (parallel with A) | `cargo check -p goat2-host-core --all-targets`, `cargo tree -e features -p goat2-host` diff empty |
| B1a | `appearance/` free files -> `goat2-host-appearance` | A train idle (it touches `core/mod.rs` imports) | lane gate of PART_HOT §5, layer check |
| B1b | `gate_log.rs`, the free part of `cua/` -> `goat2-host-cua` | B1a | same |
| B1c | `code_join.rs`, `identity.rs`, `tailnet.rs` -> `goat2-host-mesh`; `git_text_history.rs`, `text_generation_route.rs` -> `goat2-host-worktree` | B1b | same |
| F1 | `packages/v1/source-control-*/src/server`, `scripts/v1-lift.d/forge_helper.txt` | — (parallel with A, B, W) | `python3 scripts/v1-lift.py --check`, package tests, `pnpm -r typecheck` |
| F2 | `apps/forge-helper/**` | F1 | helper typecheck, test, smoke; `scripts/stage-forge-helper.sh` |
| W1 | `apps/web/tsconfig.json`, `apps/web/vite-plugin-v1.ts`, new entry files under `apps/web/src/v1/seam/goat2/` | — | `pnpm --filter @goat2/web typecheck` |
| W2 ... W6 | the call sites listed in §6, disjoint per slice | W1 | web typecheck and tests |
| W7 | `apps/web/src/v1/components/**` files in §6, `scripts/v1-lift.d/pr_panel.txt` | — | `python3 scripts/v1-lift.py --check`, web tests |

Parallel width: four streams at once (A train, B0 then B1, F1 then F2, W1 then W2-W7), the A train serial inside.

## 9. Non-goals

- Splitting the fence cluster, adding a lock-order checker, or changing any lock's scope.
- New crates for bot, mcp, control, thread_actions, worktree glue, scheduled_tasks or channels (§4.4 first).
- Moving `Host` methods out of host-core or giving ws/mcp access to `Inner`.
- Rewriting existing tests to avoid `Host::open`.
- Re-lifting GOAT 1 or changing the v1 pin of the web lift.

## Not run

- NOT RUN: any build or timing; every second in §4.3 is an estimate from W2's single loaded measurement.
- NOT RUN: `cargo check` for B0's dependency moves, `cargo tree -e features`.
- NOT RUN: `python3 scripts/v1-lift.py --check` (needs a GOAT 1 checkout); the diff of the 266 verbatim helper files between pins `25cd07b7` and `916b5ccc`.
- NOT RUN: forge-helper typecheck, test and smoke; web typecheck.
- The lock pair scan is lexical and per function: it can miss a guard passed between functions and counts sequential locks as pairs.

