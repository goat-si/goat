# Agent rules for the `goat2` branch

Every lane, reviewer and subagent working on GOAT 2 reads this file first, then `docs/lanes/PART1.md`
(and the PART file of its own lane). Lane briefs win on lane scope; this file wins on disk use.

## `$loop` to completion and the devlog (owner 2026-12-07)

Internal agents and lanes run their assigned work as a `$loop` (Plan, Audit, Build, Check, Done) until
it is done or truly blocked, without handing back half-finished work. They record durable progress,
decisions, audits and verification proofs in [`docs/design/devlog/`](./docs/design/devlog/README.md):
one `YYYY-MM-DD-<topic>.md` entry per topic, updated as the work moves, with repository-relative paths,
pinned SHAs, `NOT RUN:` lines for unrun checks, and no local paths, device identifiers or secrets.
External contributors are not asked to write devlogs.

## Worktrees, disk and caches

On 2026-11-29 all three build Macs reached 97-99% full: per-worktree `target/` folders of 5-80 GB,
about 30 throw-away review/test build folders in `/tmp` (2-11 GB each), hundreds of `.dSYM` bundles
(~18 GB in the merge checkout alone) and a kache store at 2.5x its own limit. These rules exist so
that never happens again. They are not optional.

### 1. No `.dSYM`: no debug info in dev and test builds

- The workspace dev profile (tests inherit it) builds with `debug = false`,
  `split-debuginfo = "unpacked"` and `[profile.dev.package."*"] debug = false` (root `Cargo.toml`).
  Release builds are unchanged.
- Why not line tables: on macOS, for every test or bin executable whose rustc call has any debug
  info (`line-tables-only` included), **rustc or kache writes a `.dSYM` that kache stores and
  restores next to the binary**, unless `split-debuginfo` is `off` or debug is off. With
  `unpacked` kache runs `dsymutil` itself; with `packed` (rustc's default) rustc writes the bundle
  (kache 2.4.0 `wants_debug_bundle`, `compiler/platform.rs`). On macOS `off` leaves no line
  tables anywhere, so it equals `debug = false`. Measured on 2026-11-29 (kache 2.4.0, rustc 1.95,
  clean `cargo test -p goat2-host --no-run`, `.dSYM` count / their size / `target/debug`):

  | dev profile | .dSYM | .dSYM size | target/debug | backtrace frames |
  |---|---|---|---|---|
  | full debug for workspace crates (deps already off) | 11 | 923 MB | 2.7 GB | file:line |
  | line-tables-only, unpacked | 11 | 474 MB | 2.2 GB | file:line |
  | line-tables-only, off | 0 | 0 | 1.5 GB | names only |
  | **debug = false (chosen)** | 0 | 0 | 1.4 GB | names only |

  Leftover `.rcgu.o` files (rust-lang/rust#161824) did not grow after a touch-and-rebuild in any
  row; with `debug = false` only 61 small objects (5 MB) remain, against 263 (271 MB) with line tables.
- Panic messages keep their `file:line:col` (`#[track_caller]` locations need no debug info), so
  test failures still say where they failed. For file:line in **backtrace frames**, opt in for one run:
  `CARGO_PROFILE_DEV_DEBUG=line-tables-only cargo test -p <crate>` (this run makes `.dSYM` bundles;
  opt-in backtraces show `/kache/workspace/...` paths: kache's path remap),
  then `cargo clean -p <crate>`. Never set it in a shell profile, a script or a config file, and do
  not pass `-C split-debuginfo=packed` or `RUSTFLAGS` that bring debug info back.
- Incremental compilation stays off (kache cannot cache incremental crates). Never set
  `CARGO_INCREMENTAL=1` and never override `RUSTC_WRAPPER`.
- Check after a fresh `cargo test`: `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` must print 0
  on a clean target; old bundles stay until each lane's one-time `cargo clean`.
- Enforced: `scripts/dev-machine-check.sh` (run by `scripts/disk-preflight.sh`) refuses a machine whose
  environment or cargo config turns dev debug info back on (`CARGO_PROFILE_DEV_DEBUG`, `profile.dev.debug`,
  `-g`, `-C debuginfo` or `-C split-debuginfo=packed` in any build or target rustflags), and the preflight warns with the count and
  size of leftover `.dSYM` bundles in the worktree's `target/` (it never deletes them).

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
| shard | `~/Developer/goat2_shard` (one detached worktree per Mac, created by the shard tool from `~/Developer/goat2`) | the sharded desk gate only (`lane-merge.sh --batch --shard`, `scripts/lib/shard_gate.py`): another desk's candidate, one at a time (`/tmp/goat2-shard.lock`), only while no other cargo runs on that Mac |
| dev app | `~/.cache/goat2/devbuild` (hand-over folders in `~/.cache/goat2/devbuild_out/`) | lane G's `scripts/build-dev-app.sh`; it moves a leftover `~/Developer/goat2_devbuild` there once |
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
- **Read-only review and audit subagents never run their own `swift build` or `swift test`** (owner 2026-12-23): each run
  leaves a 3-5 GiB `.build` in its nested worktree. They read the diff and the lane's own test output, and ask the lane for
  a missing run. No shared SwiftPM `--scratch-path` either: lanes would queue on one `.build/.lock` and mix branches.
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
  `scripts/sweep-lane.sh <its worktree>` (`~/Developer/goat2_<lane>`, or the GOAT-managed
  `~/.goat2/worktrees/<project>/goat2_<lane>-<id>` when GOAT's `worktree.remove` refuses it because the repository
  is not a registered project on that host) (dry run: shows what it would remove and why it
  would refuse), then the same with `--yes`. It refuses unless the worktree is clean, has no unpushed
  commits and is not `~/Developer/goat2`, `goat2_owner`, `goat2_review`, `goat2_shard` or `goat2_devbuild`. It removes the
  worktree with `git worktree remove` through its own repository (that takes the `target/` and `node_modules/` inside it along),
  deletes the lane's scratch folder, and tells kache the target is gone. Untracked root `.codexclaw/` and `devlog/` are loop
  state: they do not make a worktree dirty and go with it.
- `scripts/sweep-lane.sh [<worktree>] --build-output` (dry run, then `--yes`) keeps the worktree and removes only
  `apps/mobile-ios/.build`, `apps/mobile-android/app/build` and `apps/mobile-android/.gradle`, from idle worktrees only
  (unlocked, no process inside, nothing changed for two hours).
- The owner runs `scripts/sweep-lane.sh --list` once a day on each machine: it lists every
  `goat2_*` lane worktree (both places) with its target and mobile build size, last commit age and whether its branch is merged.

### 6. Budget per machine

| Item | Budget |
|---|---|
| merge `target/` | <= 30 GB |
| review `target/` | <= 20 GB |
| each open lane `target/` | <= 15 GB |
| kache store (`kache stats` "On disk") | <= its limit (30-60 GB by machine) |
| pnpm store | <= 25 GB (`pnpm store prune` by the owner when over) |
| free space | >= 80 GB normal, < 40 GB = builds refused |

A target over budget is trimmed by kache (see the owner list in PRD `worktree-disk`), not by a lane
deleting files.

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
  | `auto_clean_unused_units_days` | `3` (owner 2026-11-30, every machine) |
  | `auto_clean_orphaned_targets` | `true` |

- **cargo runs rustc through kache, never incrementally**: `rustc-wrapper = "kache"` under `[build]` in
  `~/.cargo/config.toml` (or `RUSTC_WRAPPER=kache`), and no `CARGO_INCREMENTAL=1` or `incremental = true` in cargo
  config (root `[profile.dev]` sets `incremental = false`). Without the wrapper a healthy daemon caches 0 B: the cloud lane VMs
  ran that way until 2026-12-04, with 14-40 GB of `target/debug/incremental` per checkout.
- `scripts/dev-machine-check.sh` checks all of this and prints what is missing with the commands to
  fix it (`scripts/test-dev-machine-check.sh` is its harness). `scripts/disk-preflight.sh` runs it, so every heavy build, merge gate and Dev app build
  (`scripts/build-dev-app.sh`, on its build host) stops on a machine that is not ready.

Global user config is the owner's, not a lane's. Lanes never edit `~/.cargo/config.toml`, `~/.npmrc`
or the kache config, and the check never changes them: it only reports. The owner's full checklist is in
PRD `worktree-disk`.

### 8. iOS / Android builds (simulators, emulators, Xcode, Gradle) (owner 2026-11-29)

On 2026-11-29 one Mac held 26 simulators (88 GB, 15 of them task-named clones like "Direction Docs iPhone 18 Pro" or
"Lane M iPhone SE", 3-8 GB each, never deleted), three simulators left booted for days, 3 Android AVDs with 7.5 GB of
quick-boot snapshots, 9.4 GB Gradle caches and 5.4 GB DerivedData. Rules:

- **Phone Use first (owner 2026-12-08).** Drive iPhones/iPads, iOS Simulators and Android emulators or devices through
  GOAT Phone Use: `device.list` / `device.open`, then `screen.phone()` in `goat_screen_run` for every UI step
  (observe, screenshot, tap, swipe, text and Korean input, opening apps). Never script UI with raw
  `adb shell input/screencap/uiautomator` or `xcrun simctl io/ui`. `adb` and `xcrun simctl` stay for build, install,
  `adb reverse`, `logcat` and boot/erase/shutdown, or a fallback after `screen.phone()` refused or failed: report that
  fallback with the refusal code and file or fix the Phone Use bug instead of silently working around it.
- **Reuse, never clone per task.** iOS: use `GOAT Dev iPhone` / `GOAT Dev iPad` (create once if missing with
  `xcrun simctl create`); to get a clean device run `xcrun simctl erase <UDID>`, never create a new named one. Android: use
  the one AVD `goat-dev`; never create an AVD per task.
- **Leave nothing running.** At the end of a task shut down the simulator you booted, by UDID (`xcrun simctl shutdown <UDID>`,
  never `shutdown all`: another lane or the owner may be using one), quit the Android emulator you started, stop Gradle daemons
  you started (`./gradlew --stop`). Start emulators with `-no-snapshot-save` (no quick-boot snapshots).
- **Shrink the shared simulators (owner 2026-12-23).** `GOAT Dev iPhone` and `GOAT Dev iPad` grow by tens of GB
  (`PRBPosterExtensionDataStore`). When one is large and `Shutdown`, periodically run `xcrun simctl erase <UDID>` on that
  named UDID only, through `apps/mobile-ios/scripts/with-sim-lock.sh`. **Permanently excluded from automatic erase and
  shutdown:** the owner's live QA pairing simulator, `iPhone 17e` on mbp-hub (`7F48C86F-2ED9-4006-9172-0D77F2046F44`).
- **Build output in the fixed scratch folder.** `xcodebuild -derivedDataPath ~/.cache/goat2/derived/<lane>`;
  Gradle builds inside the worktree. Both are removed with the lane (`scripts/sweep-lane.sh`).
- **Completion gate for iOS/Android wave lanes (owner 2026-12-23).** Right after final verification and `git push`, run
  `rm -rf apps/mobile-ios/.build ~/.cache/goat2/derived/<lane>` from the worktree root. The lane is not done before that.
- **Anything you created, you delete.** A simulator/AVD a task had to create (a specific OS/device not covered by the two
  shared ones) is deleted by that task when it ends (`xcrun simctl delete <id>`, `avdmanager delete avd -n <name>`).
- **Native app PRs show the app from their head (owner 2026-12-08, native apps 2026-12-19).** The check runs on every
  base branch, stacked trunks included. A PR numbered from the cutoff in `.github/scripts/pr-evidence.cjs` that changes
  production files under `apps/mobile-ios/` or `apps/mobile-android/` (all files except `apps/mobile-ios/Tests/**`,
  Android test source sets (a module's `src/test/` or `src/androidTest/`, or the same name plus a capitalised variant such as
  `src/testPreviewDebug/`), Markdown and `.gitignore`, so the Gradle wrapper and variant main source sets such as
  `src/debug` count) uploads the
  changed screen in Light and Dark from its current head with `scripts/pr-evidence-upload.sh`, captured on
  `GOAT Dev iPhone` or the `goat-dev` emulator, or rendered headless from the head and labelled headless when the screen
  is not reachable yet. It fails with `missing_native_screenshot` until that upload exists: after every push, capture and
  upload again (for a fork without push access, a maintainer does it from that head). Any other image or a "no UI change"
  comment does not count. Never ask for or apply `ui-screenshot-waived` on a native runtime, i18n, UI or startup
  change: it is only for test or refactor PRs with zero runtime change.
- **Simulator and emulator runs pair to an isolated GOAT Dev host and show the changed screen (owner 2026-12-10).**
  Screenshots of the first screen proved nothing. Every Simulator/emulator E2E pairs the shared device to a scratch,
  seeded GOAT Dev host started by `node scripts/mobile-paired-e2e.ts --platform ios|android` (scratch
  `~/.cache/goat2/scratch/mobile-paired-e2e/<run>/.goat2-dev`, Replay (dev) seed data or `--live-turn`; it refuses
  live data homes), never to the machine's real GOAT, and opens the screen under test (`--open-thread`, `--open-bot`,
  `--route`). A landing, splash or empty first screen is not evidence for a mobile UI change: the uploaded screenshot
  shows the changed UI populated. Procedure: `.agents/skills/test-goat-mobile/SKILL.md`.
- **Weekly sweep (owner routine, every machine):** `xcrun simctl delete unavailable`; delete non-shared named
  simulators unused for 7 days; erase stock devices with > 200 MB of data unused for 7 days; clear DerivedData older
  than 7 days, the CocoaPods cache, `~/.gradle/caches` when no Gradle is running, and AVD `snapshots/` when no emulator
  is running. Never deletes the shared devices themselves or a booted/running one, and never touches the excluded live QA
  simulator above.

#### Fast mobile UI iteration loop (owner 2026-12-19)

Never run slow `clean`, full Release, IPA, or signed APK rebuilds on every UI tweak. Match the loop to the mobile surface and keep builds incremental:

- **Native iOS (`apps/mobile-ios`, SwiftUI):** Use incremental Debug `xcodebuild` with a persistent `-derivedDataPath` (`~/.cache/goat2/derived/<lane>`), keep the shared simulator (`GOAT Dev iPhone`) open while iterating (shut it down when the task finishes), and verify live UI and Korean IME via `$phone-use` (`device.open` + `screen.phone()`). For 2–5 s visual inspection without a simulator cycle, run fast headless SwiftUI snapshot PNG tests (`UIHostingController`/`ImageRenderer` via `swift test` or `xcodebuild test-without-building`).
- **Native Android (`apps/mobile-android`, Jetpack Compose):** Use headless JVM Compose screenshot / Robolectric rendering (5–10 s on Linux/CI without an emulator or signing) and incremental `./gradlew installDebug --build-cache` + `$phone-use` (`screen.phone()`) for live checks.
- **Final Release builds:** Reserve clean, Xcode archive/IPA, and signed Gradle builds for the final pre-release QA/TestFlight/Beta pass and native-layer changes — never inner-loop UI edits.
- **Rebuild circuit breaker:** Max one build per unchanged native layer; diagnose logs before retrying.

### 9. Toolchains are owner-only (owner 2026-11-29)

Lanes never run `rustup install/update/self update`, `rustup toolchain ...`, `rustup component add`, `brew upgrade`, `nvm install`, `cargo install` of shared tools, or anything that rewrites a shared toolchain: a lane's rustup call raced another lane's build on juns-macbook-pro and left Rust 1.95 half-installed (missing libcompiler_builtins). If a lane needs a toolchain change, it asks the owner, who does it when no build runs on that machine.

### Tests with a fake child and a short deadline (owner 2026-11-30)

The Dev gate runs on a loaded Mac (`RUST_TEST_THREADS=4`), and three races of one kind blocked Dev builds (goat2-mesh `pen::dial`, fixed `7800440`; goat2-engine-codex `text_generation.rs`). Rule: a test that starts a fake child (shell, fake codex/pen/helper) and then bounds it with a deadline must first wait (bounded, e.g. up to 10 s polling) for the child to prove it started (pid file, ready line, out-path file), and only then arm the deadline it is testing. Never read back a file the child writes after a fixed sleep. Prove a new or changed test of this kind with 50 runs under CPU load (`RUST_TEST_THREADS=4` plus busy loops on every core). **Never run load or flake proofs on `juns-macbook-pro`** (the owner's daily machine; one such run drove it to load 170 and froze GOAT there, 2026-11-30): use an idle lane machine (mac-studio when quiet, the Mac mini `macmini-ts`, lidge or pen-cc for Linux), keep parallel copies <= cores/4, and make sure the run reaps every child it starts. Reviewers reject tests that do not follow this.

### Review rules (owner 2026-11-30)

Full independent review only for risky code (store/log/fold, secrets/redaction, mesh/Pen/control, computer use/screen_run,
keyed MCP, process/sandbox/permissions, contracts); UI-only, test-only, docs-only and fix-forward slices get a light check or
none. At most two rounds; round 2 only after a P0/P1; only P0/P1 block, P2/P3 always fix forward. Every review asks what GOAT 1
does here that the slice doesn't (v1 `file:line`). Host changes get a post-merge run on the other OS. Features split across
lanes ship behind a switch until the last piece lands. Details: `docs/lanes/PART1.md` "Fast merge" items 4-7.

**Replacement check (owner 2026-12-27).** When a change replaces or unifies something, every review and the lane's own
completion gate confirm, and the PR body states, that the replaced symbol or component has **0 production consumers and is
deleted**. A shadow replacement (below) is a P1 and blocks the merge.

### Landing speed (owner 2026-12-04)

The landing desk lands every READY branch in one batch train (`scripts/lane-merge.sh --batch`) with one CI run on
the tip, and bisects by squash when it is red; docs-only and TS-only lanes land themselves. A lane whose work others
depend on pushes its branch early so dependents start on it and rebase after it lands. Nobody waits for CI on a base
already known red for a recorded reason. Details: `docs/lanes/PART1.md` "Merge v4" and
`docs/operations/landing-speed.md`.

### Landing and review (owner 2026-12-07; 3-stage Batch/Train policy 2026-12-29)

- **3-stage Batch/Train merge policy (owner 2026-12-29, replaces direct per-PR merging for feature work):**
  - **Stage 1 — Individual PRs (Fast CI & wait):** Feature PRs run GitHub-hosted Fast CI (`PR Fast Gate`, plus `UI screenshot` for UI changes) on their exact head and wait for coordinator batching. **Do NOT direct-merge individual feature PRs into `goat2`.**
    - **Direct-merge exceptions:** docs-only PRs, urgent hotfixes, and CI repair PRs may still squash-merge directly (`gh pr merge --squash --match-head-commit <head>`) once Fast CI is green on their exact head.
  - **Stage 2 — Batch/Train PR (`ci:train`):** The coordinator batches 5–10 waiting PRs (or a periodic batch) onto a train branch/PR targeting `goat2` with the single opt-in label **`ci:train`**. `ci:train` automatically runs ONLY changed-area tests derived from `git diff` (changed-crate Rust tests via `scripts/ci-select-rust-crates.py`, changed Web unit + bounded Chromium browser tests excluding `browser-perf` via `scripts/ci-select-web-tests.py`, and macOS/Swift/install-script tests when touched) and automatically escalates shared core changes (`crates/goat2-contracts/**`, `packages/contracts/**`, `packages/contracts-rs/**`, root `Cargo.toml`/`Cargo.lock`, `rust-toolchain*`, `pnpm-lock.yaml`, `.github/workflows/ci.yml`, core CI routing scripts) to the full PR test matrix (`ci:full` equivalent). On same-repo PR updates (fix commits, `goat2` merges, or rebases), `Detect changed areas` runs opt-in incremental slice reuse (`scripts/ci-slice-fingerprint.py`, `scripts/ci-slice-reuse.py`) so opt-in slices that already passed with identical content-addressed inputs skip spawning runners (0 runner seconds); add label **`ci:no-reuse`** to force a fresh run of every activated slice. External forks, Dependabot PRs, and Stage 3 `workflow_dispatch` (`lane=full`) never reuse slices. Any failure is fixed on the train PR until `PR Fast Gate` is green on its exact head, then integrated cleanly into `goat2` preserving contributor `Co-authored-by:` trailers and clean commit history.
  - **Stage 3 — Pre-Nightly `lane=full`:** Run 1 official `lane=full` (`scripts/ci-full.sh <sha>`) right before cutting a Nightly/Stable release (or to recover a red base). Never dispatch `lane=full` per individual PR.
- Never rebase or force-push a PR branch. On a conflict, merge `goat2` into the branch once, resolve, push, and let fast CI run again.
- Review locally before the PR opens (at most two rounds, only P0/P1 block). Open one final PR. On an open PR there are no review rounds and no review-fix pushes: CI is the merge gate, not the review. A review by another person is the exception.
- **Stage 1 individual PRs use Fast CI only; no `ci:*` labels (owner 2026-12-27, updated 2026-12-29):**
  Authors, lanes and reviewers do not add `ci:train`, `ci:rust-test`, `ci:rust-full`, `ci:web`, `ci:macos`, `ci:mobile` or `ci:full` to individual Stage 1 PRs. `ci:train` is reserved for Stage 2 coordinator Batch/Train PRs; other `ci:*` labels go on only during a merge freeze or when the owner or a maintainer asks for them on that PR.
- **What the fast checks do not run, the author runs locally.** They never run the Rust tests, Clippy, or the full web and desktop
  suites. Before the PR opens, run the affected ones on its final head and list each command and result in the PR body, with a
  `NOT RUN:` line for everything left out. A skipped CI job is not a pass. Details: `docs/operations/landing-speed.md` section 0.
- Fixing a failing gate on an open PR (a red check, a conflict) is pushed to that PR; it is not a review round.
- A lane whose machine cannot open PRs pushes its branch (or delivers its verified bundle) and sends READY with branch, head, title and body; the coordinator opens and integrates it via the Stage 2 Batch/Train flow.
- The full suite (`lane=full` via `scripts/ci-full.sh <sha>`) is the Stage 3 pre-release and base-recovery gate (owner 2026-12-13, 2026-12-29): 1 official run on the `goat2` tip right before a release cut, or to find and fix a red base. It never runs per PR, and not continuously between releases.

### Remote machines (owner 2026-12-07)

Everything a person can do for this machine from the GOAT window also works for any machine in the mesh from the home window: provider sign-in, account change and sign-out, adding accounts, a fresh install, update and repair of providers, registries, and the Settings pages. The default is to allow it over Pen 2 under the same trust as starting a thread on that machine; the owning machine runs the action, and credentials and tokens never cross Pen 2. An action stays local-only only when it is technically impossible, and the reason is written next to the guard.

### Never print process command lines or environments (owner 2026-12-01)

On 2026-12-01 a lane subagent's process listing on pen-cc-03 printed the Cursor Cloud VM exec-daemon's
`--auth-token`, `--pty-auth-token` and `--trace-auth-token` values into a thread's tool output. Any process's argv
and environment can hold secrets, and tool output is stored and relayed. Rule for every lane, reviewer and subagent:

- Never print full process command lines: no `ps aux`, `ps -ef`, `ps -o args`/`command`, `pgrep -a`/`-f` output,
  `/proc/*/cmdline`. Use `ps -o pid,etime,comm` or `pgrep -l <name>`.
- To learn whether a process runs with a flag, grep its argv for the flag NAME only and print the match with the value
  masked (e.g. `--trace-auth-token=***`), never the raw line.
- Never print environments: no `env`, `printenv`, `set`, `/proc/*/environ`. Print a named variable only when it is
  not a secret.
- If a secret is printed anyway, say so in your report (where, never the value) so the owner can rotate it.
- Lane briefs carry this rule to subagents.

### Self-hosting isolation: scratch data homes and safe app replacement (owner 2026-12-03)

Lanes, reviewers and their tests usually run inside a live GOAT 2 app: the agent's shell is a child of that app's host,
so it inherits the host's runtime variables (`GOAT2_DATA_DIR`, `GOAT2_HOST_PORT`, `GOAT2_HOST_TOKEN`,
`GOAT2_APP_OWNER_ID`, the helper entries, `ELECTRON_RUN_AS_NODE`, ...). On 2026-12-03 a desktop host test that
passed `...process.env` to its fake host overwrote a canary `host.json` standing in for the live `~/.goat2`
(fixed in `8ac3e8b859e`); a build script that replaces the app it runs inside kills its own session mid-install and
can leave the app deleted. Rules for every lane, reviewer and subagent:

- **Scratch data home.** Anything that starts a host, a fake host or an engine, or reads a data dir, gets its own data
  dir: a `mkdtemp` folder removed by the test (`trap`/`finally`), or `~/.cache/goat2/scratch/<lane>/<name>` for longer
  probes, passed explicitly (`GOAT2_DATA_DIR=<scratch>`, a free `GOAT2_HOST_PORT`). Never point a test, probe or script
  at a live data dir (`~/.goat2`, `~/.goat2-dev`, `~/.goat2-release`) or at the port of a running host.
- **Scrub before you spawn.** A child never inherits the parent host's identity: TS tests build the child env with
  `cleanHostTestEnv(overrides)` (`apps/desktop/src/test-fixtures/cleanTestEnv.ts`: drops `GOAT2_*`, `GOAT_*`,
  `T3CODE_*`, `T3_ACP_MCP_*`, `ELECTRON_RUN_AS_NODE`, then applies the overrides), never `{ ...process.env, ... }`;
  Rust code that starts an agent or helper calls `goat2_engine_api::process::scrub_host_runtime_env`
  (`HOST_RUNTIME_ENV_KEYS` plus `ELECTRON_RUN_AS_NODE`); shell gates do what `scrub_self_hosting_env` in
  `scripts/lane-merge.sh` does (it keeps only `GOAT2_MERGE_*`, `GOAT2_MIN_FREE_GB` and `GOAT2_WARN_FREE_GB`). A new
  spawn site uses one of these; a new host runtime variable is added to the list it reads.
- **Safe app replacement.** Never quit, kill, delete or overwrite the GOAT app (or the host) that runs your own thread.
  `scripts/build-dev-app.sh` refuses to replace the app it runs inside (`check_not_replacing_self`: same bundle id or
  path, found through the macOS responsible process and the ancestor processes). From inside that app build with
  `--no-install`, or install from outside it; installing another channel side by side (Dev from inside Nightly) is
  fine. `--allow-self-replace` is only for a detached process that survives the app quitting.
- Guards print variable names, never values (the rule above), and `scripts/test-self-hosting-guards.sh` is their
  harness: run it after changing `scrub_self_hosting_env` or `check_not_replacing_self`.

## Domain features and completion

New domain features start in pure-logic crates, with host and app integration at the boundary.
Done means the capability is reachable through the packaged app and live host, with zero built-but-unwired stubs. Every capability flag has a host-handler test. Keep all three seam suites and `pnpm check:ratchets` green. Do not introduce new god files (multi-thousand-line monoliths); keep new modules cohesive, and do not mechanically split existing ~1,000-line files just to lower line-count ratchets. Default runtime mode stays **`full-access`** across every engine (`docs/DECISIONS.md`).

- **Swap-and-Delete: a replacement means the wiring moves and the old code goes (owner 2026-12-27).** A new component,
  hook, service or module that replaces or unifies an existing one lands together with both halves, in the same PR: every
  call site on the real screens and production entry points moves to the new one, and the old implementation, its
  duplicates and its tests are deleted. No parallel leftovers.
  - A **shadow replacement** counts as not implemented and is a reason to reject the PR: the new part is called only by its
    tests, an export exists only for tests, or the old code stays behind although nothing shipped calls it.
  - Before deleting an unused part, check whether the shipped code lost something it did: a state nobody sets any more, or a
    translated or safer version that was never wired in. Then wire it; do not delete it. Tests that also cover shipped code
    move to the shipped module.
  - Work split across PRs ships behind a switch, and the PR that removes the switch deletes the old path.
  - Enforced for TypeScript by `ts-unreached-modules` in `scripts/audit-unwired-seams.ts` (part of `pnpm check:ratchets`): it
    follows imports from the shipped entry points, so a use in a test does not count. Its baseline only goes down. For
    Rust, Swift and Kotlin the review check above applies.
- **Client parity pairs:** a file that starts with `// Parity-Pair: <path>` has a counterpart in the other client core (`packages/goat2-client` in TypeScript, `crates/goat2-client-core` in Rust). Change it only together with a review of that counterpart and their shared golden vector in the same PR.
- The pairs, their vectors and every intended difference are in `scripts/client-parity-pairs.json`; `pnpm check:parity` checks the markers and that a test on each side reads the vectors. `pnpm --filter @goat2/client test` and `cargo test -p goat2-client-core` replay them; CI runs the Rust replay only with the `ci:rust-test` label.
- **Provenance of everything from outside (owner 2026-12-28):** every external message (turn, steer, replay, session rule) and every external routine trigger says where it came from through the one shared model in [`provenance.rs`](./crates/goat2-host-channels/src/provenance.rs): `InputSource` and `TriggerSource` map into `ExternalMessageProvenance`, and its two renderers write the text. No per-platform note text, and no wildcard arm in a match over either enum. To add a messenger or trigger:
  1. Add the `InputSource` variant (new fields optional, so old logs decode; regenerate with `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`) or the `TriggerSource` variant, and its line in `external_platforms!`. Follow the compile errors.
  2. Record names with the message when it arrives, from the event or from memory. A message never waits for a name; without one the note shows the id. A platform whose events leave names out learns them beside an accepted message, as [`slack/names.rs`](./crates/goat2-host-channels/src/slack/names.rs) does, through the connection's own limiter and lease and within its privacy settings. Test it from an event without names. A sidecar that declares no platform or room is shown as unknown.
  3. Name a read tool only through the checks its executor runs (as `own_read_tools` does for Slack), inside `bounded_check`. Say `automatic` for the reply only on a live message in the thread that posts to that room.
  4. Add its fixture to the conformance suite [`channel_provenance_conformance.rs`](./crates/goat2-host-ports/tests/channel_provenance_conformance.rs), which does not compile without one.

## Design philosophy & UI invariants

Every agent and reviewer editing `apps/web`, `apps/desktop`, `apps/mobile-ios`, `apps/mobile-android`, `packages/provider-icons`, `packages/bot-face`, `packages/goat2-client`, `packages/shared`, or Inline Visualize assets (`crates/goat2-host-assets`) **must read root [`DESIGN.md`](./DESIGN.md), [`docs/MOTION.md`](./docs/MOTION.md), and [`.agents/skills/goat2/references/design-system.md`](./.agents/skills/goat2/references/design-system.md)** before changing UI code.

- **GOAT Design Philosophy (`PHIL-01..07`, `DESIGN.md` §1.3):** every UI change and review answers the seven review questions (one floating hero, default is silent, tactile monochrome, invariant silhouette, one control grammar per surface, optical rhythm, same soul with native geometry and data before lists).
- **Preserve existing UX & muscle memory:** never alter control order (topbar 4-chip right cluster, 44px rail, sidebar controls, composer footer), keyboard shortcuts, or `origin/goat2` host behavior unless explicitly requested.
- **Tokens, not literals (`INV-01..INV-10`):** consume semantic tokens only (`--surface-*`, `--fg-*`, `--border-*`, `--signal-*`, `--composer-float`, `--well-radius`, `--well-rim-top`, `--hairline-width`) across all 6 verified Recessed Precision Light/Dark palettes (`DESIGN.md` §2.1–§2.2) with `0.5px` Retina hairlines (`@media (resolution >= 1.5x)`); leave zero hardcoded hex/rgb/px literals and zero unwired `Planned` stubs on shipped surfaces.
- **Core visual, motion & IA invariants:** pure monochrome ink primaries (`FE-COLOR-RESTRAINT-01`, zero `border-s-2` side stripes, zero nested pill borders), flush-dock shell (`0px` outer margin) with preserved double bottom-left `14px` left-arc seams (`border-top` + `border-left` only) on Sidebar and Main Well, zero bottom merge-fade overlay (`Terminals` uses concentric `14 - 6 = 8px` recessed tray), 100% opaque default overlays and Electron windows (Liquid Glass and native macOS vibrancy / Windows Mica strictly opt-in with zero stacked blur), intact `KEYCAP-DEPTH-01`, **zero AI-slop / weird SVGs** (`✨` Sparkles, `👻` Ghost, `🚀` Rocket, `🧠` anatomical Brain, `⌘`-for-terminal) with unified `1.75px` geometric UI SVGs + `1.5px` `›_` terminal & 6-kind `14px/1.5px` work-log micro-glyphs with `3px` mid-dot dedupe (`INV-09`) + `@goat2/provider-icons` + Unified Seamless Obsidian/Porcelain 3D `@goat2/bot-face` (`0px` stroke, zero medallion backing, 2D app icon/brand mark preserved, Grok spherical eye convergence `λ₀=26°`/`R≈7.07`, `<= 1` moving face/screen) + Sculpted Velvet Acoustic Live Orbs (`450ms` silence-stop + offscreen `IntersectionObserver` pause gate, `docs/MOTION.md`), 2-line description menus/pickers (fixed `16px` icon gutter, `13px` semibold Title + `12px` muted Description, right `✓` on flat menu rows only, `12px`/`4px`/`8px` concentric geometry, full-bodied concentric effort slider, `:focus-visible`-only rings), strict `720px` single-column Settings stack with `>` inner drill-down across 4 groups · 13 pages (including first-class `Fleet`, `Machines`, and `Devices` inside `System`) and `UX-STATE-01` progressive disclosure (1-line summary rows by default, raw technical lists/CLI paths inside `Details` with zero `break-all` orphan wraps, security/approval exceptions always surfaced), open TipTap 3 Live WYSIWYG Memory (no dev toolbar or mode toggle), pure CSS `:hover` (`0ms`/`90ms`) + `55ms` resize handles + `1Hz` discrete sidebar ring + zero `transition-all` / standing `will-change` / `box-shadow` transitions, `12px` clamped hard reading typography floor with Korean sans stack & `>= 600` emphasis, synced Web/Rust Inline Visualize bootstrap, and `RENDER-STABILITY-01/02` zero-flicker streaming.
- **Native mobile parity:** `apps/mobile-ios` and `apps/mobile-android` follow the Mobile Parity Baseline (`DESIGN.md` §10.2): concentric `24pt` (iOS) / `28dp` (Android) cards, one fixed native header per route with zero scrolling-away back buttons, `>= 44×44pt` / `48×48dp` hit targets, preserved swipe-back and unsaved/fullscreen guards, a `12px` text floor, and screenshots taken at the untouched resting `y = 0`.
- **The React Native app is archived (2026-12-23).** `apps/mobile/` was removed. Its last source is branch `archive/rn-mobile-legacy`, tag `archive-rn-mobile-legacy-20261223`. Do not add it back; mobile work goes to `apps/mobile-ios` and `apps/mobile-android`. Docs, devlogs and code comments that name `apps/mobile/` refer to that tag.

## CI policy (compressed / batched CI — maintainer decision)

- Windows-sensitive same-repo PRs run the lidge cross-check; `ci:windows` opts in and `lane=windows` checks the workspace. Fork PRs skip it for self-hosted runner safety.

- Repo Hygiene and lane landing gates enforce `scripts/check-discipline.ts` on added lines of each change.

- **Owner & contributor PRs = fast-only default -> batched squash:** both owner and contributor PRs run only (a `push` to `goat2`/`main` from a PR merge skips every job in 0s; force pushes and direct pushes/branch merges run the fast subset) the fast Linux subset in `.github/workflows/ci.yml`: `Repo Hygiene`, `Detect changed areas`, `PR Fast Gate`, path-filtered `Fast TypeScript checks` (`pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm lint:oxlint` with the `@goat2/oxlint-plugin` tests, the `@goat2/client` suite and the web core parity gate), and changed-crate-scoped `Fast Rust check` with its Windows twin `Fast Windows Rust check` (`cargo fmt --check`, and every target of the affected crates + reverse dependents via `scripts/ci-select-rust-crates.py`, split over parallel jobs that `scripts/ci-fast-check.sh` runs; fail-open to every crate on root manifests/lockfile/toolchain/CI changes). Docs/governance-only diffs skip code checks; Rust-free UI/mobile/v1 diffs skip Rust. PRs squash into `goat2` in batches; `.github/workflows/client-packages.yml` runs only on `packages/{contracts,shared,pen-protocol}/**`, `@goat2/contracts-rs`, `@goat2/usage-model`, `@goat2/client` (`packages/shared` forwards into it), and root manifests. The native apps have their own path-filtered workflows that run for pull requests on any base branch that contains them (native pull requests target trunk branches; drafts skip until Ready or a `ci:run`/`ci:full` label). Their builds run on our own machines, Android on `lidge` and iOS on `mac-studio` (owner 2026-12-27); fork and Dependabot pull requests always stay on GitHub-hosted runners: `native-ios.yml` on `apps/mobile-ios/**` (the SwiftPM package, all but the `@main` shell in `Sources/AppEntry`; Xcode 27.x on `mac-studio`, 27.2 on the hosted `xcode-27`: `swift build --build-tests` with warnings as errors, `swift test`, and a generic iOS Simulator `xcodebuild` build for the UIKit code) and `native-android.yml` on `apps/mobile-android/**` (JDK 17: `:app:assemblePreviewDebug` and the preview, dev and production debug unit tests; the SDK and Gradle home stay on the `lidge` slot's disk through `scripts/ci-lidge-android.sh`, never in the Actions cache).
- **Pen and PR gate:** Ready PRs changing `pen/**` run Pen critical automatically. Activated PR jobs must succeed; inactive jobs may be skipped.
- **Draft PRs, fork safety & selective small slices:** Draft PRs (owner or contributor) skip expensive TS/Rust compiles (running only `Repo Hygiene` + `changes` + `PR Fast Gate`) until marked Ready (`ready_for_review`) or opted in via maintainer labels: `ci:run` (run fast checks on draft), `ci:train` (Stage 2 Batch/Train PRs — automatically routes changed-area Rust tests, changed Web unit + bounded Chromium browser tests excluding `browser-perf`, and macOS/Swift/install-script tests from `git diff`, escalating shared core changes to `ci:full`), `ci:rust-test` (touched-crate `cargo test`), `ci:rust-full` (`--workspace` check + Clippy), `ci:web`, `ci:macos`, `ci:render`, `ci:mobile`, `ci:login`, `ci:mesh`, or `ci:full` (all PR slices; distinct job names never satisfy release gates). Contributor fork PRs **never** touch self-hosted `lidge` or `mac-studio` runners (`ubuntu-latest` / `macos-15` only); PR checks only restore the hosted caches `fast-check` and `fast-check-windows`; `fast-check-cache-refresh.yml` starts the `goat2` jobs that save them (`lane=warm-fast-cache`) when one is missing or old. For a tiny manual Rust slice on any branch, dispatch `ci.yml` with `lane=rust-crates` + `crates=<csv>` (ignored on `lane=full`).
- **Login and mesh slices:** ready PRs touching login paths run Login critical; `ci:login` and `ci:mesh` opt into broader slices, also dispatchable on an exact SHA.
- **Dependabot (#5570):** Dependabot PRs skip every CI job in 0s until a maintainer adds `ci:run` or `ci:full`, and never run on self-hosted runners. Details: `docs/operations/dependabot.md`.
- **Full suite is manual batch-only:** the heavy release-gated jobs (`Rust` lint + 7 test shards, `Web & Desktop`, `Web browser`) run **only** via `workflow_dispatch` on an exact `goat2` commit (`scripts/ci-full.sh <sha> [--lane full|rust|web]`). Never dispatch full CI per PR: it runs on the integration tip before a release cut and to recover a red base ("Landing and review"). Never add macOS/Windows `pull_request` jobs or full-suite `push` triggers.
- **Concurrency & exact-head verification:** `pull_request` cancels superseded runs (`cancel-in-progress: true`); `goat2` pushes finish in-flight runs (`cancel-in-progress: false`); `workflow_dispatch` runs per-`run_id` so merges never cancel evidence (cancel superseded manual runs with `gh run cancel`). Missing, skipped, cancelled, timed-out, or older-head runs are not passing evidence; never rerun passing checks on unchanged code or leak `[skip ci]` into squash subjects. Releases require green `ci.yml` `lane=full` covering all 7 `REQUIRED_CI_JOBS` on the exact SHA (`docs/RELEASE.md`, `MAINTAINERS.md`).

## Contributor commit attribution & fix-carry policy

- **Preserve authorship & credit:** preserve original contributor git authorship on normal merges and rebases. Whenever carrying, superseding, rebasing, or reimplementing another author's PR, include a literal `Co-authored-by: <Name> <<email>>` trailer. Prose alone (e.g. `"Carries #N by @user"`) is ignored by GitHub's contributor graph. Distinguish PR authors from issue reporters (credit issue reporters in prose unless they authored code).
- **Use account-linked email:** do not copy an unlinked work or machine email from branch commit metadata. Use the contributor's GitHub-linked address — prefer the numeric noreply form `<id>+<login>@users.noreply.github.com` so GitHub resolves the contributor profile.
- **Squash-merge credit preservation:** custom squash commit messages (`gh pr merge --squash --body ...` or manual squash) overwrite PR-body and branch-commit trailers. Always pass the literal `Co-authored-by:` trailer in the final squash commit message, use `--match-head-commit <sha>` on contributor heads, and verify the **actual landed commit** (`git log -1 --format=%B <sha>` and GitHub commit-author resolution) before declaring attribution complete.
- **Fork push-permission (`maintainerCanModify`) decision tree:**
  1. Check `gh pr view <n> --json maintainerCanModify,isCrossRepository,headRefName,headRepositoryOwner`.
  2. If `maintainerCanModify == true` and editing the contributor's fork is authorized/appropriate: push small follow-up fixes directly to the fork branch preserving original commits and authorship (prefer direct fix/carry over stalling behind repeated `REQUEST_CHANGES` rounds), or squash-merge with `--match-head-commit` keeping contributor credit.
  3. If `maintainerCanModify == false` (org fork, "Allow edits by maintainers" unchecked, read-only/deleted fork) or pushing into their fork is unauthorized or risky: open a clean carry branch/PR targeting `goat2`, cite `Supersedes #<n>` / `Carries #<n>` (and `Closes #<issue>`), keep contributor commits or carry the verified `<id>+<login>@users.noreply.github.com` `Co-authored-by:` trailer in branch commit, PR description, and final squash message.
- **Immutable history & forward repair:** never strip or rewrite authorship credit in git history, release tags, or release notes (including when a maintainer steps down). If a published/protected landing ever drops credit, record forward attribution in `CREDITS.md` plus a forward attribution commit rather than rewriting history.

## Issues, pull requests, branch & security hygiene

- **Branches:** `goat2` is the default branch and single integration line for GOAT 2 (Rust + pnpm + Go `pen/`; `dev` is GOAT 1 maintenance only). Stacked child PRs targeting another open PR's head are retargeted to `goat2` once the parent lands.
- **PR contract & merge-union checks:** fill `.github/PULL_REQUEST_TEMPLATE.md` (`Summary`, `Verification` with exact commands/results — never claim unrun suites passed — `Checklist`). A PR that changes UI code (`apps/web`, `apps/desktop`, `packages/bot-face`, `packages/provider-icons`, `packages/agent-cursor`) shows the changed UI from its head in the PR description: drag in a screenshot or short video, or run `scripts/pr-evidence-upload.sh <pr-number> <file>` from that head; never commit screenshots to the branch (the PR Evidence check; a maintainer may waive it with `ui-screenshot-waived` or a "no UI change" comment). Native app PRs (`apps/mobile-ios`, `apps/mobile-android`, on any base branch) need an upload of the changed screen in Light and Dark from the final head (section 8). Watch downward-only ratchets (`pnpm check:ratchets`, `scripts/check-layers.py --manifests`) and exhaustive unions across concurrent branches; gate combined batch tips (`scripts/lane-merge.sh --batch`).
- **Security & workflow trust boundaries:** pre-disclosure security working notes belong only in scratch space (`~/.cache/goat2/scratch/` or `mktemp -d`), never in tracked directories. GitHub Actions edits must use least-privilege `permissions:`, `persist-credentials: false`, expressions passed via `env:` (never raw `${{ ... }}` in `run:`), and zero untrusted PR-head execution on self-hosted runners or with write tokens.
- Authoritative governance and contributor rules: [`CONTRIBUTING.md`](./CONTRIBUTING.md) and [`MAINTAINERS.md`](./MAINTAINERS.md).
