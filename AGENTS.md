# Agent rules for the `goat2` branch

Every lane, reviewer and subagent working on GOAT 2 reads this file first, then `docs/lanes/PART1.md`
(and the PART file of its own lane). Lane briefs win on lane scope; this file wins on disk use.

## Five anti-bloat principles

1. Solve one problem in the owning module. Avoid pass-through wrappers.
2. Wire replacements into production, transfer regression coverage and delete the old path in the same PR.
3. Prove behavior. Default to zero new tests. Extend existing tests for uncovered risks and keep them stable across refactors.
4. Let code explain what happens. Reserve comments for constraints the code cannot express.
5. Keep ratchets downward-only and fix the cause of a failed check. PR size has no limit. Above 500 net production lines, prefer a split by responsibility.

Read the [anti-bloat rules and gate limits](./docs/operations/landing-speed.md#01-repo-ratchets--bloat-gate)
and follow the [three-stage landing policy](./docs/operations/landing-speed.md).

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
| lane | the **GOAT-managed worktree** GOAT created when the owner launched the lane (`<GOAT data dir>/worktrees/<project>/<branch>-<id>`, e.g. `~/.goat2/worktrees/goat2/goat2_<lane>-<id>`), its own `target/` | that lane, while the lane is open; GOAT's worktree retention/cleanup owns its lifetime |
| review | `~/Developer/goat2_review` (one detached worktree per machine) | every independent review on this machine |
| shard | `~/Developer/goat2_shard` (one detached worktree per Mac, created by the shard tool from `~/Developer/goat2`) | the local sharded check only (`scripts/lib/shard_gate.py`): another desk's candidate, one at a time (`/tmp/goat2-shard.lock`), only while no other cargo runs on that Mac |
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
- **Native Android (`apps/mobile-android`, Jetpack Compose):** Use headless JVM Compose screenshot / Robolectric rendering (5–10 s on Linux/CI without an emulator or signing) and incremental `./gradlew :app:installDevCutoverDebug --build-cache` + `$phone-use` (`screen.phone()`) for live checks.
- **Final Release builds:** Reserve clean, Xcode archive/IPA, and signed Gradle builds for the final pre-release QA/TestFlight/Beta pass and native-layer changes — never inner-loop UI edits.
- **Rebuild circuit breaker:** Max one build per unchanged native layer; diagnose logs before retrying.

### 9. Toolchains are owner-only (owner 2026-11-29)

Lanes never run `rustup install/update/self update`, `rustup toolchain ...`, `rustup component add`, `brew upgrade`, `nvm install`, `cargo install` of shared tools, or anything that rewrites a shared toolchain: a lane's rustup call raced another lane's build on juns-macbook-pro and left Rust 1.95 half-installed (missing libcompiler_builtins). If a lane needs a toolchain change, it asks the owner, who does it when no build runs on that machine.

### Tests with a fake child and a short deadline (owner 2026-11-30)

The Dev gate runs on a loaded Mac (`RUST_TEST_THREADS=4`), and three races of one kind blocked Dev builds (goat2-mesh `pen::dial`, fixed `7800440`; goat2-engine-codex `text_generation.rs`). Rule: a test that starts a fake child (shell, fake codex/pen/helper) and then bounds it with a deadline must first wait (bounded, e.g. up to 10 s polling) for the child to prove it started (pid file, ready line, out-path file), and only then arm the deadline it is testing. Never read back a file the child writes after a fixed sleep. Prove a new or changed test of this kind with 50 runs under CPU load (`RUST_TEST_THREADS=4` plus busy loops on every core). **Never run load or flake proofs on `juns-macbook-pro`** (the owner's daily machine; one such run drove it to load 170 and froze GOAT there, 2026-11-30): use an idle lane machine (mac-studio when quiet, the Mac mini `macmini-ts`, lidge or pen-cc for Linux), keep parallel copies <= cores/4, and make sure the run reaps every child it starts. Reviewers reject tests that do not follow this.

### Review and landing

Require independent review for high-risk changes to store/log/fold, secrets/redaction, mesh/Pen/control,
computer use/screen_run, keyed MCP, process/sandbox/permissions or contracts. **Mass deletions** are
high risk even in test-only PRs and require the same review.
For bulk removals, trace consumers and map each protected regression to surviving coverage before approval.
Low-risk UI, tests, docs and small fixes need at most a light check. Every review compares GOAT 1 behavior
at a pinned v1 `file:line`. Check host changes on the other OS after landing.

Review locally before opening one final PR. Only P0/P1 block and warrant a second round. Fix P2/P3 forward.
After opening, push gate and conflict fixes to the same PR. Only a human review can reopen the discussion.

[Landing speed](./docs/operations/landing-speed.md) governs delivery over older lane instructions.
Never rebase or force-push a PR branch. Stage 1 feature PRs, including TypeScript-only changes, wait for the
coordinator's Stage 2 `ci:train` PR. Every ready PR needs `PR Fast Gate` and `Repo Ratchets & Bloat Gate`
on the exact head, plus applicable UI evidence. Reserve `lane=full` for Stage 3.

### Remote machines (owner 2026-12-07)

Everything a person can do for this machine from the GOAT window also works for any machine in the mesh from the home window: provider sign-in, account change and sign-out, adding accounts, a fresh install, update and repair of providers, registries, and the Settings pages. The default is to allow it over Pen 2 under the same trust as starting a thread on that machine; the owning machine runs the action, and credentials and tokens never cross Pen 2. An action stays local-only only when it is technically impossible, and the reason is written next to the guard.

### Control authority and approvals (owner 2026-12-31)

Permanent policy. It replaces older rules that keep a control action behind a terminal, a Settings page or an
approval in every mode.

- **One owner authority.** A top-level User Agent conversation and a top-level conversation of an active local-owner
  GOAT Bot have identical permissions. Every permission check that depends on the kind of thread uses
  `bot::capabilities::is_local_owner_conversation` (`authorize_local_owner` for an MCP caller), never its own
  `ThreadKind::User` or `ThreadKind::Bot` test. External channels, non-owner and archived bots, and child and worker
  threads stay restricted by the shared capability boundary.
- **Full control in `full-access`.** This covers all 78 writable settings (readable and writable, with no `valueHidden` on a
  setting that is not a secret), all 36 UCP actions, SSH onboarding, `pen.*`, and saving, rotating and deleting Vault
  secrets, `media-gen` and `speech` keys included. Other modes, and runs no person stands behind, get one approval card in
  the chat. Never answer with a dead end that sends the person to a terminal or a Settings page.
- **Secrets.** `never share` items are refused with `secret_never_shared`. `secret.fetch` follows an ask rule the owner set
  on one secret, in `full-access` too. A secret with no rule or with "use without asking" runs directly there. Values are
  masked in logs, errors and receipts, and a stored value is never read back in plain text. A one-time invite is in one
  tool answer and is not kept.
- **Only three guardrails ask in every mode, `full-access` included:** `vaultFenceEnabled`, `machine.decommission` and
  `identity_set`. Adding a fourth needs an owner decision.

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
Ship each capability through the packaged app and live host. Keep all three seam suites and `pnpm check:ratchets` green.
Host-handler changes require proof. Keep a focused test when the change affects auth, persistence, concurrency, protocol or data safety and no existing test catches the regression. Extend the owning test first.
Default runtime mode stays **`full-access`** across every engine (`docs/DECISIONS.md`).

- **Swap-and-Delete.** Move every production caller in the same PR. Check for lost behavior before removal,
  including safer or translated paths that never reached users. Transfer regression coverage to the shipped
  module before deleting duplicates and obsolete tests. A feature split across PRs stays disabled until complete.
  Delete the old path when removing the switch.
- The author and reviewer verify the replacement and record in the PR body that the old symbol has
  **0 production consumers and is deleted**. A replacement reachable only from tests or an abandoned old implementation blocks as P1.
  `ts-unreached-modules` in `scripts/audit-unwired-seams.ts` checks TypeScript entry points against a
  downward-only baseline. Review Rust, Swift and Kotlin wiring manually.
- **Client parity pairs:** a file that starts with `// Parity-Pair: <path>` has a counterpart in the other client core (`packages/goat2-client` and `packages/bot-face` in TypeScript; `crates/goat2-client-core`, `crates/goat2-client-markdown` and `crates/goat2-bot-face` in Rust). Change it only together with a review of that counterpart and their shared golden vector in the same PR.
- The pairs, their vectors and every intended difference are in `scripts/client-parity-pairs.json`; `pnpm check:parity` checks the markers and that a test on each side reads the vectors. The tests of the packages and crates above replay them (for the client core, `pnpm --filter @goat2/client test` and `cargo test -p goat2-client-core`). Run both sides locally for a changed pair.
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
- **Core visual, motion & IA invariants:** pure monochrome ink primaries (`FE-COLOR-RESTRAINT-01`, zero `border-s-2` side stripes, zero nested pill borders), flush-dock shell (`0px` outer margin) with preserved double bottom-left `14px` left-arc seams (`border-top` + `border-left` only) on Sidebar and Main Well, zero bottom merge-fade overlay (`Terminals` uses concentric `14 - 6 = 8px` recessed tray), 100% opaque default overlays and Electron windows (Liquid Glass and native macOS vibrancy / Windows Mica strictly opt-in with zero stacked blur), intact `KEYCAP-DEPTH-01`, **zero AI-slop / weird SVGs** (`✨` Sparkles, `👻` Ghost, `🚀` Rocket, `🧠` anatomical Brain, `⌘`-for-terminal) with unified `1.75px` geometric UI SVGs + `1.5px` `›_` terminal & 6-kind `14px/1.5px` work-log micro-glyphs with `3px` mid-dot dedupe (`INV-09`) + `@goat2/provider-icons` + Unified Seamless Obsidian/Porcelain 3D `@goat2/bot-face` (`0px` stroke, zero medallion backing, 2D app icon/brand mark preserved, Grok spherical eye convergence `λ₀=26°`/`R≈7.07`, `<= 1` moving face/screen) + Sculpted Velvet Acoustic Live Orbs (`450ms` silence-stop + offscreen `IntersectionObserver` pause gate, `docs/MOTION.md`), 2-line description menus/pickers (fixed `16px` icon gutter, `13px` semibold Title + `12px` muted Description, right `✓` on flat menu rows only, `12px`/`4px`/`8px` concentric geometry, full-bodied concentric effort slider, `:focus-visible`-only rings), strict `720px` single-column Settings stack with `>` inner drill-down across the groups and pages of `SETTINGS_GROUPS` (`apps/web/src/settings/SettingsNav.tsx`, including first-class `Fleet`, `Machines`, and `Phone & Devices`) and `UX-STATE-01` progressive disclosure (1-line summary rows by default, raw technical lists/CLI paths inside `Details` with zero `break-all` orphan wraps, security/approval exceptions always surfaced), open TipTap 3 Live WYSIWYG Memory (no dev toolbar or mode toggle), pure CSS `:hover` (`0ms`/`90ms`) + `55ms` resize handles + `1Hz` discrete sidebar ring + zero `transition-all` / standing `will-change` / `box-shadow` transitions, `12px` clamped hard reading typography floor with Korean sans stack & `>= 600` emphasis, synced Web/Rust Inline Visualize bootstrap, and `RENDER-STABILITY-01/02` zero-flicker streaming.
- **Native mobile parity:** `apps/mobile-ios` and `apps/mobile-android` follow the Mobile Parity Baseline (`DESIGN.md` §10.2): concentric `24pt` (iOS) / `28dp` (Android) cards, one fixed native header per route with zero scrolling-away back buttons, `>= 44×44pt` / `48×48dp` hit targets, preserved swipe-back and unsaved/fullscreen guards, a `12px` text floor, and screenshots taken at the untouched resting `y = 0`.
- **The React Native app is archived (2026-12-23).** `apps/mobile/` was removed. Its last source is branch `archive/rn-mobile-legacy`, tag `archive-rn-mobile-legacy-20261223`. Do not add it back; mobile work goes to `apps/mobile-ios` and `apps/mobile-android`. Docs, devlogs and code comments that name `apps/mobile/` refer to that tag.

## CI evidence

- Follow the [CI routing table](./docs/operations/landing-speed.md#ci-routing). Fork and Dependabot PRs use
  hosted runners only. See [Dependabot policy](./docs/operations/dependabot.md).
- Match required checks to the current head. Missing, skipped, cancelled, timed-out or stale results cannot
  satisfy an active check. Keep `[skip ci]` out of squash subjects. See [release evidence](./docs/RELEASE.md).

## Contributor commit attribution & fix-carry policy

- **Preserve authorship & credit:** preserve original contributor git authorship. Whenever carrying, superseding or reimplementing another author's PR, include a literal `Co-authored-by: <Name> <<email>>` trailer. Prose alone (e.g. `"Carries #N by @user"`) is ignored by GitHub's contributor graph. Distinguish PR authors from issue reporters (credit issue reporters in prose unless they authored code).
- **Use account-linked email:** do not copy an unlinked work or machine email from branch commit metadata. Use the contributor's GitHub-linked address — prefer the numeric noreply form `<id>+<login>@users.noreply.github.com` so GitHub resolves the contributor profile.
- **Squash-merge credit preservation:** custom squash commit messages (`gh pr merge --squash --body ...` or manual squash) overwrite PR-body and branch-commit trailers. Always pass the literal `Co-authored-by:` trailer in the final squash commit message, use `--match-head-commit <sha>` on contributor heads, and verify the **actual landed commit** (`git log -1 --format=%B <sha>` and GitHub commit-author resolution) before declaring attribution complete.
- **Fork push-permission (`maintainerCanModify`) decision tree:**
  1. Check `gh pr view <n> --json maintainerCanModify,isCrossRepository,headRefName,headRepositoryOwner`.
  2. If `maintainerCanModify == true` and editing the contributor's fork is authorized/appropriate: push small follow-up fixes directly to the fork branch preserving original commits and authorship. Follow the same landing policy as for other PRs.
  3. If `maintainerCanModify == false` (org fork, "Allow edits by maintainers" unchecked, read-only/deleted fork) or pushing into their fork is unauthorized or risky: open a clean carry branch/PR targeting `goat2`, cite `Supersedes #<n>` / `Carries #<n>` (and `Closes #<issue>`), keep contributor commits or carry the verified `<id>+<login>@users.noreply.github.com` `Co-authored-by:` trailer in branch commit, PR description, and final squash message.
- **Immutable history & forward repair:** never strip or rewrite authorship credit in git history, release tags, or release notes (including when a maintainer steps down). If a published/protected landing ever drops credit, record forward attribution in `CREDITS.md` plus a forward attribution commit rather than rewriting history.

## Issues, pull requests, branch & security hygiene

- **Branches:** `goat2` is the default branch and single integration line for GOAT 2 (Rust + pnpm; `pen/` holds the Pen 2 protocol, test vectors and installers; `dev` is GOAT 1 maintenance only). Follow the [stacked PR procedure](./docs/operations/landing-speed.md#stage-1-individual-pr) for dependent branches.
- **PR contract & merge-union checks:** fill `.github/PULL_REQUEST_TEMPLATE.md` (`Summary`, `Verification` with exact commands/results — never claim unrun suites passed — `Checklist`). A PR that changes UI code (`apps/web`, `apps/desktop`, `packages/bot-face`, `packages/provider-icons`, `packages/agent-cursor`) shows the changed UI from its head in the PR description: drag in a screenshot or short video, or run `scripts/pr-evidence-upload.sh <pr-number> <file>` from that head; never commit screenshots to the branch (the PR Evidence check; a maintainer may waive it with `ui-screenshot-waived` or a "no UI change" comment). Native app PRs (`apps/mobile-ios`, `apps/mobile-android`, on any base branch) need an upload of the changed screen in Light and Dark from the final head (section 8). Check exhaustive unions and layer boundaries (`python3 scripts/check-layers.py --manifests`) on the combined train head.
- **Security & workflow trust boundaries:** pre-disclosure security working notes belong only in scratch space (`~/.cache/goat2/scratch/` or `mktemp -d`), never in tracked directories. GitHub Actions edits must use least-privilege `permissions:`, `persist-credentials: false`, expressions passed via `env:` (never raw `${{ ... }}` in `run:`), and zero untrusted PR-head execution on self-hosted runners or with write tokens.
- Authoritative governance and contributor rules: [`CONTRIBUTING.md`](./CONTRIBUTING.md) and [`MAINTAINERS.md`](./MAINTAINERS.md).
