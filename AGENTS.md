# Agent rules for the `goat2` branch

Every lane, reviewer and subagent working on GOAT 2 reads this file first, then `docs/lanes/PART1.md`
(and the PART file of its own lane). Lane briefs win on lane scope; this file wins on disk use.

## Worktrees, disk and caches

On 2026-11-29 all three build Macs reached 97-99% full: per-worktree `target/` folders of 5-80 GB,
about 30 throw-away review/test build folders in `/tmp` (2-11 GB each), hundreds of `.dSYM` bundles
(~18 GB in the merge checkout alone) and a kache store at 2.5x its own limit. These rules exist so
that never happens again. They are not optional.

### 1. No `.dSYM`, line tables only

- The workspace dev profile builds with `debug = "line-tables-only"`, `split-debuginfo = "unpacked"`
  and `[profile.dev.package."*"] debug = false` (landed by lane A in the root `Cargo.toml`). Backtraces
  keep file:line; debuggers lose local variables. Do not change these, and do not pass
  `-C split-debuginfo=packed`, `CARGO_PROFILE_DEV_DEBUG`, `CARGO_PROFILE_DEV_SPLIT_DEBUGINFO` or
  `RUSTFLAGS` that bring full debug info back. Need a debugger for one crate? Use
  `CARGO_PROFILE_DEV_PACKAGE_<crate>_DEBUG=true` in that one shell, and `cargo clean -p <crate>` after.
- Incremental compilation stays off (kache cannot cache incremental crates). Never set
  `CARGO_INCREMENTAL=1` and never override `RUSTC_WRAPPER`.
- Check after a fresh `cargo test`: `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` must print 0.

### 2. Where builds may live (fixed folders, never `mktemp`)

Lane worktrees are created by GOAT, not by hand (owner rule 2026-11-29): the owner launches a lane with
`workspaceStrategy {type: "worktree", baseRef: "goat2", branch: "goat2_<lane>", startFromOrigin: true}`, so the
folder lives in GOAT's managed worktrees path and GOAT's retention, cleanup preview and snapshot rules cover it.
That is the default; a hand-made worktree elsewhere is an exception the owner chooses for a reason (say why in the lane brief), and it is then outside GOAT's automatic cleanup. Older lanes still in `~/Developer/goat2_<x>` keep working
there until they end, then `scripts/sweep-lane.sh` removes them.

Each machine has a small, fixed set of build folders. Nothing else may hold a `target/`.

| Role | Folder | Who builds there |
|---|---|---|
| merge | `~/Developer/goat2` (its own `target/`) | the merge script only |
| lane | the **GOAT-managed worktree** GOAT created when the owner launched the lane (`<GOAT data dir>/worktrees/<project>/<branch>-<id>`, e.g. `~/.goat/desktop-nightly/worktrees/goat/...` on this Mac), its own `target/` | that lane, while the lane is open; GOAT's worktree retention/cleanup owns its lifetime |
| review | `~/Developer/goat2_review` (one detached worktree per machine) | every independent review on this machine |
| dev app | `~/Developer/goat2_devbuild` | lane G's `scripts/build-dev-app.sh` |
| scratch | `~/.cache/goat2/scratch/<lane>/` | e2e app copies, fixture repos, probes |

- **Per-worktree `target/`, no shared `CARGO_TARGET_DIR`.** Cargo locks a whole target/build dir per
  build, so lanes sharing one would queue behind each other and thrash each other's features. kache
  already shares compiled dependencies between worktrees as copy-on-write clones, so a second
  worktree costs only its own crates. (`du` and Finder count those clones again in every folder;
  `df` and `kache stats` show the real cost.)
- **Reviews reuse the one review worktree**: create it once with
  `git -C ~/Developer/goat worktree add --detach ~/Developer/goat2_review origin/goat2`, then per review
  `git -C ~/Developer/goat2_review fetch -q origin <branch> && git -C ~/Developer/goat2_review checkout -q --detach <sha>`
  and build there. Its `target/` is reused, so a review rebuilds only what changed. Reviews never clone
  into `/tmp/goat2-review-*` or set a fresh `CARGO_TARGET_DIR`. If two reviews must run at once on
  one machine, the second waits (`mkdir /tmp/goat2-review.lock`, same owner-file rule as the merge
  lock) or runs on another machine.
- **Scratch is overwritten, not accumulated**: an e2e run or probe deletes its own scratch folder
  at the start of the next run (`rm -rf ~/.cache/goat2/scratch/<lane>/<name>` then recreate it), and
  `trap` removes a temp dir it made with `mktemp`. Logs may still go to `/tmp/*.log`.
- Spotlight must not index build output: `scripts/disk-preflight.sh` drops a `.metadata_never_index`
  file into each `target/`, the review worktree and `~/.cache/goat2` (it creates markers, it never
  deletes anything).

### 3. Node packages

- One pnpm store per machine (`pnpm store path`, default `~/Library/pnpm/store/v11`). Never pass
  `--store-dir` or `--package-import-method copy`, never `npm install` in this repo.
- On macOS pnpm's default `packageImportMethod: auto` imports from the store as APFS clones, so a
  worktree's `node_modules` (190-760 MB by `du`) shares blocks with the store. Keep that default.
- The pnpm global virtual store (`enableGlobalVirtualStore: true` in `pnpm-workspace.yaml`, which makes
  each worktree's `node_modules` a thin layer of symlinks) is a proposal, not on yet: lane G turns it on
  only after `pnpm -r typecheck`, `cargo test -p goat2-engine-sdk`, the Electron dev build and the
  Playwright e2e pass with it in one worktree.

### 4. Free-space preflight (refuse, do not guess)

- Run `scripts/disk-preflight.sh` before every heavy command: `cargo test --workspace`,
  `cargo build --release`, `pnpm install`, the dev-app build, Playwright/e2e. The merge script runs it
  before taking the lock.
- It exits 1 below **40 GB free** (`GOAT2_MIN_FREE_GB`) and warns below 80 GB. On exit 1 the lane stops,
  says so in its report (`disk: <N> GB free on <host>, preflight refused`) and asks the owner with
  `aside session queue`. Never free space by deleting other lanes' folders, the kache store or the pnpm
  store yourself.

### 5. Lane end = worktree and target removed

- When a lane's last merge is pushed (or the owner closes the lane), the lane runs
  `scripts/sweep-lane.sh ~/Developer/goat2_<lane>` (dry run: shows what it would remove and why it
  would refuse), then the same with `--yes`. It refuses unless the worktree is clean, has no unpushed
  commits and is not `~/Developer/goat2`, `goat2_owner`, `goat2_review` or `goat2_devbuild`. It removes the
  worktree with `git worktree remove` (that takes the `target/` and `node_modules/` inside it along),
  deletes the lane's scratch folder, and tells kache the target is gone.
- The owner runs `scripts/sweep-lane.sh --list` once a day on each machine: it lists every
  `goat2_*` worktree with its target size, last commit age and whether its branch is merged.

### 6. Budget per machine

| Item | Budget |
|---|---|
| merge `target/` | <= 30 GB |
| review `target/` | <= 20 GB |
| each open lane `target/` | <= 15 GB |
| kache store (`kache stats` "On disk") | <= its limit (30-60 GB by machine) |
| pnpm store | <= 25 GB (`pnpm store prune` by the owner when over) |
| free space | >= 80 GB normal, < 40 GB = builds refused |

A target over budget is trimmed by kache (see the owner list in the private PRD page
https://goat2.lidgeai.com/prd/worktree-disk), not by a lane deleting files.

### 7. What the machines need (owner, once per machine)

Lane machines need kache 2.4.0+ with these settings; the product build and CI must still work without
kache. kache is a tool of the lane machines, not a dependency of the product: the repo has no
`.cargo/config.toml` with a rustc-wrapper and nothing in `Cargo.toml` names it, so a machine without
kache (and CI, `CI` set) builds normally, only slower.

- **kache 2.4.0 or newer**, with `kache-engine` beside it and the daemon running
  (`kache daemon status`). kache 1.x is refused: it runs dsymutil and floods `target/` with `.dSYM`.
- **`[cache]` settings** (`kache config list`):

  | key | value |
  |---|---|
  | `local_max_size` | set, sized per machine (e.g. "30GiB") |
  | `auto_recover_min_free_bytes` | set, sized per machine (e.g. "40GiB") |
  | `auto_recover_targets` | `true` |
  | `auto_clean_superseded_executables` | `2` |
  | `auto_clean_unused_units_days` | `7` |
  | `auto_clean_orphaned_targets` | `true` |

- `scripts/dev-machine-check.sh` checks all of this and prints what is missing with the commands to
  fix it. `scripts/disk-preflight.sh` runs it, so every heavy build, merge gate and Dev app build
  (`scripts/build-dev-app.sh`, on its build host) stops on a machine that is not ready.

Global user config is the owner's, not a lane's. Lanes never edit `~/.cargo/config.toml`, `~/.npmrc`
or the kache config, and the check never changes them: it only reports. The owner's full checklist is on
the private PRD page above.

### 8. iOS / Android builds (simulators, emulators, Xcode, Gradle) (owner 2026-11-29)

On 2026-11-29 one Mac held 26 simulators (88 GB, 15 of them task-named clones like "Direction Docs iPhone 18 Pro" or
"Lane M iPhone SE", 3-8 GB each, never deleted), three simulators left booted for days, 3 Android AVDs with 7.5 GB of
quick-boot snapshots, 9.4 GB Gradle caches and 5.4 GB DerivedData. Rules:

- **Reuse, never clone per task.** iOS: use `GOAT Dev iPhone` / `GOAT Dev iPad` (create once if missing with
  `xcrun simctl create`); to get a clean device run `xcrun simctl erase <id>`, never create a new named one. Android: use
  the one AVD `goat-dev`; never create an AVD per task.
- **Leave nothing running.** At the end of a task: `xcrun simctl shutdown all`, quit the Android emulator, stop Gradle
  daemons you started (`./gradlew --stop`). Start emulators with `-no-snapshot-save` (no quick-boot snapshots).
- **Build output in the fixed scratch folder.** `xcodebuild -derivedDataPath ~/.cache/goat2/derived/<lane>`;
  Gradle builds inside the worktree. Both are removed with the lane (`scripts/sweep-lane.sh`).
- **Anything you created, you delete.** A simulator/AVD a task had to create (a specific OS/device not covered by the two
  shared ones) is deleted by that task when it ends (`xcrun simctl delete <id>`, `avdmanager delete avd -n <name>`).
- **Weekly sweep (owner routine, every machine):** `xcrun simctl delete unavailable`; delete non-shared named
  simulators unused for 7 days; erase stock devices with > 200 MB of data unused for 7 days; clear DerivedData older
  than 7 days, the CocoaPods cache, `~/.gradle/caches` when no Gradle is running, and AVD `snapshots/` when no emulator
  is running. Never deletes the shared devices themselves or a booted/running one.
