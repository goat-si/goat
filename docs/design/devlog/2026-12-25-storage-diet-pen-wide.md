# Storage diet across GOAT 2 and Pen

## Goal

A GOAT 2 host gives back the disk its finished work no longer needs, by itself, and says truthfully how
much that was. Compiled output of idle worktrees goes automatically (after a set time, over a size budget, or
when the disk is low), sizes count only what a removal frees, and `goat2 storage` shows and reclaims it.

## Baseline & Audit Evidence

Baseline `6542e8a2c35` (origin/goat2, 2026-12-25). Sizes observed read-only on one busy Linux host with 83
managed worktree records, 34 of them holding build output. GB = 10^9 bytes.

### Build output in managed worktrees (observed)

"Frees" counts files with one hard link only.

| Folder | Thread state | n | On disk | Frees |
|---|---|---|---|---|
| `target/` | run active | 4 | 235.98 | 223.75 |
| `target/` | idle < 2 h | 1 | 54.29 | 47.23 |
| `target/` | idle 2-6 h | 2 | 119.75 | 111.94 |
| Android `app/build` | idle 2-6 h | 2 | 1.17 | 1.17 |
| Android `app/build` | idle 6-24 h | 5 | 8.62 | 8.62 |
| `node_modules` | idle 2-24 h | 8 | 9.46 | 0.29 |
| `node_modules` | idle > 2 days | 7 | 17.45 | 0.82 |

### Every surface

| Surface | Observed | What reclaims it today | Verdict |
|---|---|---|---|
| Worktree build output | about 460 GB on disk | only a person's click (`clean_worktree_build_artifacts`) | **gap: D1-D4** |
| Whole idle worktrees | - | `cleanup_run` hourly: snapshot, trash, retention | works, unchanged |
| Thread blobs | 1.93 GB, 111,226 files; 0.05 GB of it idle > 7 days | cold pass every 15 min, 7 days idle, 1 day on a low disk | works, unchanged |
| Thread logs | 0.30 GB | same pass seals to zstd | works, unchanged |
| Checkpoint indexes | 0.03 GB | rescue refs expire after 30 days | too small, unchanged |
| Managed repository mirror | 2.98 GB, 2 packs, 10 loose objects | geometric repack (`worktree/repack.rs`) | works, unchanged |
| SQLite files | 0.33 GB; one file has 9.6 MB free pages | `sqlite_space` incremental vacuum, WAL limit | works, unchanged |
| Agent temp folders | 0.44 GB | `diagnostics/reclaim`: 7 days, high mark 4 GiB | works, unchanged |
| Uploads, screen, browser | < 0.2 GB | `uploads/sweep.rs`, artifact sweep | works, unchanged |
| Pen state | 184 KB | `pen/internal/daemon/logcap.go` caps the log at 4 MiB plus one copy | nothing to gain, `pen/` untouched |

### What is inside `target/` (observed, single-link bytes, 9 folders, all with Cargo's `CACHEDIR.TAG`)

| Part | GB |
|---|---|
| `debug/deps` | 390.92 |
| `debug/build`, `.fingerprint`, `examples`, `incremental` | 1.97 |
| files in `debug/` that also have a link in `deps` | 5.86 |
| anything else (other folders, 24 loose files) | 0.71 |

### Findings in code

- F1: `worktree/build_artifacts.rs` removes build output only when a person asks. Nothing calls it on a schedule.
- F2: its built-in folders are the top-level `target` and `node_modules`. Others need goat.json `buildOutputs`.
- F3: both disk walkers (`disk_usage.rs` and `disk_usage_macos.rs`) count a hard-linked file once in full, also when its
  other links are outside the tree. On Linux 17.45 GB is reported for `node_modules` that frees 0.82 GB.
- F4: `clean` checks the lease, busy threads and GOAT terminals, but neither other processes nor other GOAT homes.
- F5: `storage breakdown` counts build output, checkpoints, artifacts and Pen state inside wider totals or not at all.

## Decisions (revision 3, after audit round 2)

- **D1 Automatic pass.** NEW `crates/goat2-host-worktree-runtime/src/worktree/build_reclaim/`: `mod.rs` (loop, state),
  `plan.rs` (pure rules), `producers.rs` (what a tool made), `remove.rs` (checks and deletion). Started from
  `cleanup_start_schedule`, tracked for shutdown. It looks every 10 minutes, or every `storage_cleanup_sweep` when that is
  shorter, and never runs when that option is None. It waits while memory, thermal or event-loop pressure lasts. Linux and
  macOS only, as the existing reclaimer, because open files cannot be read elsewhere.
  A worktree qualifies only when it is managed (recorded, same identity), linked, present, not a main checkout, and holds no
  project. This is read again under the lease. One guard covers automatic and requested passes, separate from the cold pass.
- **D2 When it goes.** Idle time counts from the latest of thread activity and the newest change in the output's top levels.
  Oldest first:
  - idle for `worktreeBuildOutputHours` (default 24): always;
  - idle for 2 hours: while the reclaimable output of idle worktrees is over `worktreeBuildOutputBudgetGib` (default 50), down
    to 80% of it, or while the volume that holds the worktrees is low (`space::level` of that path), until it is not.
  - Output of worktrees in use does not count towards the budget: it cannot go.
  - Off when `worktreeBuildOutputHours` is null or `cleanup_core::rules()` is None (cleanup turned off).
  - On by default. It does not wait for the first-run worktree preview, because no worktree, branch or file a tool cannot
    make again is removed.
- **D3 What goes: only what a build tool provably made.** Manifests come from `git ls-files`, so they are tracked files.
  - Cargo: next to a tracked `Cargo.toml`, a real `target/` with a valid `CACHEDIR.TAG`. In `debug` and `<triple>/debug`
    folders that hold `.cargo-lock`: `deps`, `build`, `.fingerprint`, `incremental`, `examples`, and files in the profile
    folder that are links to a removed file.
  - SwiftPM: next to a tracked `Package.swift`, a `.build/` with `workspace-state.json`: `<triple>/debug`. No lock check is
    confirmed for it, so it needs the longer of 24 hours and the setting.
  - Gradle is left out: a tracked `build.gradle` does not prove who made a file in `build/`, and debug and release output mix.
    It was 9.8 GB of the idle output here. It goes with the whole worktree, or by a click through `buildOutputs`.
  - Every folder must be ignored by git, with nothing tracked and no repository inside; the folder that will hold the renamed part must be ignored too. A part holding a database file
    (`.db`, `.sqlite`, `.sqlite3`, `.mdb`, or a `-wal` file) stays whole.
  - Changed on 2026-12-29 for release profiles, nested target folders and Swift 6 (2026-12-29-storage-diet-wave-4.md).
  - Never automatic: `release` profiles, `.dSYM` of releases, Gradle `build/`, `node_modules`, `dist`, `.gradle`,
    goat.json `buildOutputs`. A person's click keeps working for those as today. `clean` is not changed.
  - Under 64 MiB freed: not worth a rebuild, stays.
- **D4 Checks.** Planning and removal both read: threads (busy, `live_thread_ids_for_cleanup`, pinned, unfinished),
  `other_homes`, open terminals. Unreadable means keep. Removal, in order:
  1. exclusive workspace lease, then all of the above again;
  2. exclusive non-blocking `flock` on every existing `.cargo-lock`, `.cargo-build-lock` and `.cargo-artifact-lock` of the profile,
     opened without following links and held to the end; one that is taken keeps the folder;
  3. no process has a file open, runs or works anywhere in the worktree, and nothing is mounted in it: `diagnostics::reclaim`
     exports its `in_use` reading with process ids. Every holder is looked at. Only this host's own handles on the exact lock files
     of step 2 are left out;
  4. measure again, take `.fingerprint` first and keep the others if it cannot go, rename the part to `.goat-aside-<id>` in the same folder, check 3 again, put it back if it now fails;
  5. unlink a file in the profile folder only when it is the same file (device and inode) as one in a renamed part;
  6. delete through `safe_remove_dir_all` bounded to the worktree, in `spawn_blocking`, stopping between parts on shutdown.
  A leftover `.goat-aside-*` (or one that could not go back) is removed by the next real pass under the same checks. A dry run
  leaves it.
- **D5 True sizes.** Both walkers count a hard-linked file only when all its links were seen inside the tree.
  The pass keeps its own sizes in `build-output-reclaim.json`, re-measures a folder only when its newest change moved, and
  measures for at most 60 seconds per pass. An unknown size does not count towards the budget, is shown as unknown, and
  does not stop the age rule. It never reads the inventory's 10-minute memory of failed walks.
- **D6 CLI.** `compact_storage` (local connections only) gets an optional `buildOutputs`. With it the host runs only the
  build-output pass, never the cold pass, and refuses `minIdleDays`. The answer carries an optional report: totals, `remaining`,
  at most 200 worktree rows and `truncated`. A request works for at most 40 seconds (the handler answers within 50), and the CLI
  asks again while work remains and progress is made. The way in is a thin `WsHost` method, implemented in goat2-host-core
  (87,294 of 88,000 lines) by one `WorktreeRuntimePort` method.
  `goat2 storage reclaim --build-outputs [--dry-run | --yes] [--json]` sends `dryRun: true` unless `--yes` is given. It uses the
  age setting, or 24 hours when the setting is null. It refuses `--days` and `--cache-dir`, needs a running host, says "update
  GOAT 2" when an older host refuses the field, and reports a timeout as outcome unknown. `storage breakdown` gets `details`
  (build outputs, checkpoints, artifacts, Pen state) beside the totals, so nothing is counted twice; labelled logical bytes.
- **D7 No UI.** The settings are read and written with `environment.settings_read` and `environment.settings_update`.
- **D8 kache.** Links from `target/` keep entries in the compiler cache, so removing idle output also lets its own cleanup work.
  GOAT gets no dependency on kache. The effect is measured in Phase B; any `kache clean --orphans` step stays in `scripts/`.

## Audit round 1 (Opus 5.6 high): GO-WITH-FIXES, 1 P0, 7 P1

| Finding | Resolution |
|---|---|
| P0-1 a folder name and git ignore prove nothing | D3: tool markers, tracked manifests, named parts, database files kept |
| P1-1 other GOAT homes | D4 |
| P1-2 build starting between check and deletion | D4 steps 2-4; Windows excluded in D1 |
| P1-3 `clean` removes everything | own removal in `remove.rs`, `clean` untouched |
| P1-4 macOS walker | D5, both walkers |
| P1-5 budget measuring | D5 own size record and limits |
| P1-6, P1-7 CLI list and scope | D6 asks the host, same rules |
| P2 budget, volume, double counting, schedule option, settings route | D2, D2, D6, D1, D7 |

## Audit round 2 (same reviewer): GO-WITH-FIXES, 1 P0, 2 P1

| Finding | Resolution |
|---|---|
| B1 Gradle output is not proven | left out of the automatic pass (D3) |
| B2 the open-file check sees our own Cargo locks | exact lock files of this process left out (D4 step 3) |
| B3 candidate scope missing | restated and read again under the lease (D1) |
| P2 frame meaning, time, guard, wiring, `.fingerprint` order | D6, D6, D1, D6, D4 step 4 |
| P3 report cap, older host, null setting, ignored aside, leftovers, re-measure, dry run, link-safe open | D3, D4, D6 |
| P3 SwiftPM index `.mdb` may keep `debug` whole | accepted: it errs on keeping; see Open Gaps |

## Audit round 3 (same reviewer): B1-B3 closed, 2 findings on one proposed shortcut

The shortcut was to read open files with `worktree/handles.rs`. It is not used, which closes both.

| Finding | Resolution |
|---|---|
| N1 (P0) `handles.rs` does not see mounts inside the output | `in_use` reads `/proc/self/mountinfo`; test with a mount |
| N2 (P1) `handles.rs` misses non-ASCII paths under a C locale | `in_use` reads `/proc` or sets the locale; test with a Korean path |
| P2, P3 every holder, one check after all renames, linked files | D4 steps 3 to 5 |
| P3 processes of other users are not seen | see Open Gaps |

Plan state after round 3: 0 open P0, 0 open P1.

## Wiring (four layers)

| Layer | Automatic pass | Sizes | CLI |
|---|---|---|---|
| Contract | two nullable integers in `StorageCleanupSettings` and its patch | none | optional field on `compact_storage` and `StorageCompaction` |
| Domain | `build_reclaim/{plan,producers}.rs` | `disk_usage.rs`, `disk_usage_macos.rs` | `storage_breakdown` |
| Host | `build_reclaim/{mod,remove}.rs`; one `WorktreeRuntimePort` method | inventory, report | `storage_compact.rs` calls it through `WsHost` |
| Surface | settings read/update, one host log line per pass | Storage page numbers | `goat2 storage` |

Field chain: `storage_cleanup.rs` (default, bounds, patch, apply), `packages/contracts/src/storageCleanupSettings.ts`, which fill in the
defaults when the host leaves the fields out (the client's table of what a host sends leaves them out too); blessed schemas, generated TypeScript,
`fixtures.gen.ts`; fixtures `storage_cleanup_settings`, `host_settings_file`, `normalize`, `host_frame/settings`; test
`c537_storage_cleanup.rs`. Kotlin reads known keys only; no Swift reader found. Bounds: hours 2-8760, budget 1-100000.

## Tests (each fails before its change)

- Kept: active run, live session, pinned, unfinished; another home's idle thread; unreadable home records; unmanaged, main and project-holding worktrees; no tag or a
  wrong tag; untracked manifest; tracked or unignored file; nested repository; database file; linked output, linked parent;
  held Cargo lock; a process working elsewhere in the worktree; open files unreadable; thread busy between plan and removal;
  process starting after the rename (put back); `node_modules`, `release`, Gradle `build/`, loose files in `target/`.
- Rules: 23 h and 25 h; budget with three outputs, oldest first, stops at 80%; low volume with 1 h and 3 h; another low
  volume; SwiftPM at 3 h under a low disk stays; setting null; cleanup off; schedule option None.
- Removal: source, HEAD and status identical before and after; the next `cargo build` works; leftover aside removed, but not by a dry run; Cargo output does go while this host holds its locks; `.fingerprint` that
  cannot go keeps `deps`; second pass
  frees 0; dry run removes 0 bytes and lists the same candidates; shutdown between parts.
- Sizes: links outside the tree count 0, links inside count once, both walkers agree; unknown size.
- CLI: dry run, yes, needs approval, no host, refused flags, timeout, older host, null setting, no cold pass; breakdown totals unchanged by details.

## Verification

`cargo test` and Clippy `-D warnings` on every touched crate; `cargo fmt --all --check`; `pnpm check:ratchets`, `check:parity`,
`check:layers`; `node scripts/check-discipline.ts`. A fixture built by real Cargo measures bytes before and after.
`go test` applies only if `pen/` changes, which this plan does not do.

## Build (Phase B)

Where the code is: worktree/build_reclaim/ in goat2-host-worktree-runtime (rules, producers, removal, host side), the
"Links" count in worktree/disk_usage.rs and its macOS walker, "holders" in diagnostics reclaim/in_use.rs,
storage_breakdown/details.rs, and cli/domains/storage_build_outputs.rs. The low-disk check is per worktree, by its own volume.

Found while building:

- A lock closed by the removal stayed held while the host was starting another process (the child has a copy of the
  descriptor until it runs its own program). The removal now unlocks by name.
- Existing defect, fixed here because D4 relies on it: worktree/other_homes.rs looked for the workspace at the top of a
  thread's card.json, but the store writes {"v", "card", "fold"}. Idle threads of another GOAT app on the machine never
  protected their worktree, from this pass or from the removal of whole worktrees. Its test used the wrong shape.
- Right after a build a helper of the compiler cache can still work in the worktree. The cleanup then keeps the output
  and the next pass takes it. No idle worktree with build output on the measured host was held by any process.

### Measured before and after

| Fixture | Before | After | Reported |
|---|---|---|---|
| Real Cargo project, 12 programs, debug and one release build | 59,473,920 B | 819,200 B | 58,589,184 B |

The rest of the difference (65,536 B) is the folders themselves. HEAD and status are the same before and after, the release
program stays, and "cargo run" builds again. Run it with
"cargo test -p goat2-host-worktree-runtime --lib -- --ignored --nocapture measure_a_real_cargo_project".

Compiler cache (D8): after a build from its store, files in target/debug have a second name in the store. With the parts
gone the store's file has one name left, so its own size limit can take it. GOAT calls nothing.

Expected on the measured host from the sizes above (computed, not run on live data): about 112 GB from the two worktrees idle
for 2 to 6 hours once the 50 GiB limit applies. None of the Cargo output there was idle for 24 hours.

### Tests that notice a broken check

Removed or broken on purpose, one at a time, each caught by a test that passes without the change (13):

- removal: the second look after the rename, unlocking by name, keeping database files, leaving out our own locks
- planning: a refusal ends trimming in the planner, and the pass tells the planner about it
- sizes: a dry run uses a recent size, a remembered small size never refuses, reading sizes leaves half of the time
- other GOAT apps: a thread that only names its folder counts; an unknown wrapper, a malformed folder or a card of unknown
  shape keeps every worktree

## Code review round 1 (fresh Opus 5.6 high): GO-WITH-FIXES, 0 P0, 1 P1

| Finding | Resolution |
|---|---|
| P1-1 a remembered small size keeps output for ever once a compiler cache lets go of its copy | sizes are good for 6 hours and never refuse; the removal always reads again, a dry run does for small or unknown sizes |
| P2-1 renames made leftovers look new | the profile folder's own time no longer counts |
| P2-2, P2-5 time spent on sizes | half of a pass at most, 15 s per output, longest waiting first; answer within 50 s; the CLI asks again |
| P2-3 output that cannot go pushed others out | only what may go counts, planned again after each removal or refusal |
| P2-4 a stop half way lost the freed bytes | reported, with what is left |
| P2-6 a run waited for the deletion | lease and locks end once the parts have private names |
| P2-7 file work on async workers | moved to blocking threads |
| P2-8 missing or weak tests | added; the schedule test asks whether a task was started |
| P3-2, P3-3, P3-4, P3-5, P3-6, P3-7 | git and path checks repeated under the lease; NUL-separated check-ignore; locks unlocked on failure; freed bytes in the row; earlier totals in the error; the request ends with the host |
| P3-1, P3-8, P3-9 | see Open Gaps |

## Code review round 2 (same reviewer): PASS, 0 P0, 0 P1

Fixed after the verdict: R2-1 (after a refusal only what is over the whole limit goes), R2-2 (a dry run uses recent sizes), R2-3
(time for sizes starts after git and the open files), R2-8 (another app's card of unknown shape keeps everything; a thread that
only names its folder counts). R2-4 to R2-7 and R2-9 are open below.

## Final code review (fresh Opus 5.6 high, 2f47bad29455): PASS, 0 P0, 0 P1

| Finding | Resolution |
|---|---|
| P2-1 the check for a repository GOAT keeps, and giving a lease back after a refusal, ran on async workers | both on blocking threads |
| P3-1 this file said every fix after round 2 had a test; R2-1 in the pass, R2-2 and R2-3 had none | tests added, see the list above |
| P3-2 only a card that was no object counted as unknown | an unknown wrapper and a malformed workspace or folder count too. A renamed "workspace" still reads as none |
| P3-3 reading sizes could use up a request | at most half of the time left when it starts; the CLI asks again when a look found nothing yet, and says so when it ends that way |
| P3-4 a late dry run spoke of a removal | its own text |

## Found by the full test run after that review

goat2-host-ws tests/wire_budget.rs failed: the two new settings made the answers every client loads at start 7 to 55 bytes larger than
their limits. The limits stay. The host now leaves both settings out while they have their defaults, as it does with
automaticAccountSwitching; null still means off, and clients read an absent one as its default.

Follow-up review of that change and the fixes above (same reviewer, e1f2b2044e): PASS, 0 P0, 0 P1. Its findings:

| Finding | Resolution |
|---|---|
| P2-1 a reader no longer saw the two settings at their defaults | settings_read, "goat2 settings get" and "goat2 config export" always show both |
| P3-1 a chosen value equal to the default is not stored, so a new default would change it | said beside the constants |
| P3-2 the field chain above named the removed client defaults | corrected |

These three were fixed after that review and not reviewed again. check:parity asks for a client change beside a new wire shape. There is
none to make: no screen shows the settings and only the CLI asks for this cleanup. A Parity-Waiver line in the commit says so.

CI on e6bd7b6353 found an import that only Unix code used, which failed the Windows check; it is now named where it is used. The
other fast checks passed there, the wire budget included.

## Open Gaps

- NOT RUN: macOS and Windows builds and tests, SwiftPM output made by a real build, a removal on live data.
- The architect consultation of the internal loop was not used; the independent plan audit covers this plan.
- Gradle output of idle worktrees stays until the worktree goes. SwiftPM output may stay when its index holds a database file.
- R2-4: a request whose removal takes over 50 s answers with an error, without what that pass already freed (the host log has it).
- R2-5: leftovers in a worktree that is in use again wait until it is idle.
- R2-6: a person's "Clean build output" during an automatic deletion of the same folder can report a failure; a second click works.
- R2-7: an output that takes over 15 s to read may never count towards the size limit. The age rule still removes it.
- R2-9: no test for the 50 s answer, shutdown during a request, the measuring order, and the CLI asking again after empty passes.
- P3-1: a process of the same user that hides its files (an SSH agent) is not seen, as in the existing reclaimer.
- P3-8: a file linked between two listed build folders counts in neither row of the inventory.
- P3-9: the breakdown's details are a second bounded walk, so the command can take twice its time limit.
- Open files of other users (root, containers) cannot be read. Their Cargo builds still show through the lock files.
- Existing, not changed here: whole-worktree removal uses `worktree/handles.rs`, which misses non-ASCII paths under a C locale (N2).
- Sizes come from one Linux host. macOS was read in code only.
