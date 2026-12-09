# 2026-12-09: runtime updater core fixes (#4769)

Lane: fix GitHub issue #4769 on top of origin/goat2 b7d7708e91 (includes #4782, #4784, #4785).
Class: C4 (provider path discovery on Windows, install locking, version verification, timeouts).
Scope: crates/goat2-host-core/src/runtime_locations.rs, crates/goat2-engine-acp/src/registry/*,
crates/goat2-host-service/src/service/fleet_latest.rs and the fleet updater's live backend
(fleet_updater/live_backend*.rs, versions.rs, one new module). Admission and orchestration in
fleet_updater.rs (#4768) and manager classification and shims in runtime_install*.rs (#4770) stay
untouched; the only edits there are named below.

## Plan

1. **Windows provider paths in runtime-locations (P0).** `record_from` keeps a binary only when
   `path.starts_with('/')`, so `C:\...` and `\\server\share\...` provider binaries never reach the
   record that `runtime_install_windows::probe` reads as `Source::Provider`. Expose the record's own
   rule (`runtime_install::absolute_field`, renamed `is_absolute_record_path`, made pub) and use it.
   Test: Windows drive and UNC paths survive `record_from` and `render_record` -> `parse_record`.
2. **One package manager per prefix (P1).** Applies run up to 4 at once and `running_updates` keys by
   (target, row), so two npm CLIs in one prefix run two global npm installs together. New module
   `fleet_updater/live_backend_guard.rs`: a process-wide map of async mutexes keyed by
   (machine, package root) for `NpmGlobal`, `NpmMigrate`, `WindowsNpm` (prefix, Windows-normalized)
   and `BunGlobal` (root). The apply waits for it (bounded by the apply budget, item 5), and the owned
   guard moves into the waiter task, so it is held until the installer ends even after GOAT stops
   waiting. Different machines and prefixes keep running in parallel. Test: two npm runtimes in one
   fake prefix applied with `tokio::join!`; the fake npm records overlap.
   NOT IN SCOPE: `install_recipes.rs` keeps its own `Semaphore(1)` (goat2-host-engines, first
   installs); no on-disk cross-process lock (one host process runs the fleet updater).
3. **POSIX `--version` (P1).** `probe_script` and `version_command` (runtime_install.rs, the two
   `--version` lines only) stop merging stderr and require exit 0; the probe keeps up to 5 stdout lines.
   `extract_version_text` scans every line for a version token and returns None when there is none
   (no more first-line text as a version). Post-update verification: the new version must be newer than
   the old one (`runtime_update_available`), and installs pinned to the offered version (npm, npm
   migrate, Windows npm, OpenCodex) must land on exactly that version. Tests: a fake CLI printing
   `(node:PID) ExperimentalWarning` on stderr probes and updates cleanly; an update that downgrades,
   or a `--version` exiting non-zero, fails; an npm update landing off the pin fails.
4. **ACP Registry installs (P1).** `ensure_global_package` takes the install lock
   (`<package root>.lock`) around discover/install/receipt; receipts use a unique temp name
   (uuid v4); an install lock is held in-process by an async mutex per lock path (same-process waiters
   queue instead of spinning 30 s) and its file is touched every 60 s while held, so a 20 min download
   never looks stale at 5 min; `uv tool list` matching drops `[extras]`; an npm that resolves to
   `volta-shim` is refused for the isolated `--prefix` install. Tests in the registry suites.
5. **Timeout budgets (P1).** New `ApplyBudget` (deadline on tokio's clock): every step of
   `apply_runtime_update` is bounded by min(its own timeout, time left); the installer wait is
   min(update_wait, time left - verify reserve) and an update that cannot get a minimum wait is not
   started. Budget = update_wait + 45 s overhead = 285 s < apply_timeout 300 s.
   `sync_opencodex` shares one 28 s budget (< sync_timeout 30 s) across facts, capabilities and sync.
   Tests: budget arithmetic against `FleetUpdaterConfig::default()` and paused-clock unit tests.
6. **Feed checks (P2).** A forced check forgets cached feed misses: `FleetBackend::forget_feed_misses`
   (default no-op) called from `check_with_force` when `force` (the only fleet_updater.rs behavior
   edit). One shared `reqwest::Client` with per-request timeout; fetch failures keep their reason
   (HTTP status, timeout, size) in a debug log while the wire reason stays
   `latest_version_feed_unreachable` (no contract change). npm registry: `NPM_CONFIG_REGISTRY` /
   `npm_config_registry`, then `~/.npmrc` `@scope:registry=` and `registry=`, then the default;
   an explicit `with_npm_registry_base_url` still wins. The abbreviated-packument Accept header does
   not apply: GOAT reads `/<pkg>/latest` (one version manifest, 2-6 KB measured 2026-12-09).

## Verification

cargo test -p goat2-host-service fleet / runtime_install, -p goat2-host-core runtime_locations,
-p goat2-engine-acp registry; cargo clippy -D warnings and fmt on the three crates;
pnpm check:ratchets; python3 scripts/v1-lift.py --check; node scripts/check-discipline.ts origin/goat2 HEAD.


## Audit round 1 (Terra xhigh, REJECT) and how the plan changed

- R1 P1 prefix lock misses RecipeInstalls and other host processes: new shared primitive
  `goat2_engine_api::install_lock` (per-path in-process async mutex + OS advisory file lock via
  `File::try_lock`, polled on tokio's clock; the file is never deleted, the OS releases it on close or
  process death). `install_lock::npm_global()` (per-user file in the temp dir) is taken by every local
  fleet npm update (`NpmGlobal`, `NpmMigrate`, `WindowsNpm`) and by `RecipeInstalls` npm installs
  (install_recipes.rs, after its existing permit). Remote targets: in-process per (target, package root);
  NOT IN SCOPE: another coordinator or the remote's own host installing into the same remote prefix.
- R1 P1 monotonic verify: new `fleet_latest::compare_versions` (x.y.z plus semver prerelease
  identifiers; None when not comparable). After an update: comparable versions must be newer than before;
  pinned installs (npm, npm migrate, Windows npm, OpenCodex) must equal the offered version; unpinned
  ones (self-updaters, Bun `@latest`) must be at least the offered version. Not comparable: only the
  exact offered version counts as updated.
- R1 P1 ACP lock: the package lock covers the agent's receipts across versions
  (`package-installs/<agent>.<kind>.lock`); binary and package locks use the shared OS-lock primitive
  (no mtime staleness, no unlink by path). Wait bound = install timeout + 1 min. Paused-clock test:
  a second install never steals a lock whose holder is still downloading, however old its mtime.
- R1 P1 budgets from the configured outer limits: `entries::execute_runtime_apply_with_timeout` and the
  Home sync call scope a task-local deadline (outer timeout minus min(10%, 10 s)); the live backend uses
  it (default: its own when unset), clips every step, the installer wait and the Claude retry wait,
  keeps a verify reserve of min(30 s, budget/4), and does not start an installer with less than
  min(10 s, budget/10) to wait. Test: a 5 s apply_timeout with a hanging installer answers
  "still running" from inside the budget instead of the outer "timed out".
- R1 P2s: a digit-only version is accepted only when it is the whole line; the probe flattens its
  stdout lines into the CAND field (tabs and newlines become spaces); the npm registry comes from this
  coordinator's env/.npmrc (scoped first), is part of the cache key, lines with `${...}`, comments and
  quotes are handled, and only the host is ever logged; Volta: refused only when npm's real path is
  `volta-shim`/`volta-shim.exe` (fixtures for both cases). Windows `probe` -> `Source::Provider` with
  `C:\\` paths needs a Windows host: NOT RUN locally (CI cross-check). Bun stays `@latest` (#4747 owns
  bun_script); verification requires at least the offered version.


## Audit round 2 (Terra xhigh, REJECT) and dispositions

- R2 P1 remote npm lock: SSH (and local POSIX) npm updates run under `under_npm_lock`: perl
  (`flock(2)`, fd kept across exec) or flock(1) holds `$HOME/.cache/goat2/locks/npm-global.lock` in
  the installer process itself, so it is held until the installer ends, also after GOAT stops waiting
  or SSH disconnects; the same file `RecipeInstalls` and other GOATs lock. Neither tool: refused
  (exit 75). NOT RUN: an SSH target in tests (the wrapper is the same script; local POSIX runs it).
- R2 P1 unorderable versions: `runtime_update_available` offers nothing when latest cannot be
  ordered against a readable current; `10` -> `9` is ordered (never offered).
- R2 P2 registry from the target: kept as a limitation; the feed uses this coordinator's npm config;
  the install itself runs the target's npm pinned to the offered version.

## Proof

Red at base (production files at HEAD c827c92ead reverted to base for the host-service run, tests
from this branch; ACP and core tests on base code):

- `runtime_locations::...windows_provider_binaries_are_recorded_and_read_back`: left `[]`.
- ACP `install_lock_tests`: all 4 failed (OVERLAP; second download opened while the first held the
  lock; `fast-agent-acp[cli]` not resolved; Volta shim reached `InstallFailed`).
- host-service: 9 of 10 failed: Node warning became the version; `env: node: No such file or
  directory` became the version; 1.5.22 -> 1.5.20 reported Updated; npm landing on 0.175.0 for an
  offered 0.174.0 reported Updated; `OVERLAP` with two npm updates in one prefix; a slow update
  ended as "runtime update timed out after 10s"; `10` -> `9` offered; version text tests.
  `a_self_update_past_the_offered_version_is_updated` passed at base (regression guard).

Green on the branch: the same tests pass; fleet/runtime_install/runtime_locations filter 152 passed;
`cargo fmt --check` and `cargo clippy --all-targets -D warnings` on goat2-engine-api,
goat2-engine-acp, goat2-host-engines, goat2-host-core, goat2-host-service exit 0;
`python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD`
0 findings.

Existing test edits: `probed_runtime_versions_are_checked` (text without a version is now None, the
bound is checked on a JSON version); install_recipes tests run with `with_npm_lock(None)` so they
never lock a file in the real home.

NOT RUN: Windows host (`runtime_install_windows::probe` with a recorded `C:\\` binary as
`Source::Provider`, Windows npm lock); an SSH target; base run of
`the_npm_feed_follows_the_users_npmrc` (base reads registry.npmjs.org over the network).


## C-Gate review (codex xai/grok-4.7 xhigh, owner directive): APPROVE WITH CHANGES, no P0/P1

- P2 lock wait shorter than a live holder: fixed, npm updates wait for the lock as long as the
  installer wait (POSIX script and Windows lock); a late start is reported as still running.
- P2 npx receipt returned before the lock: fixed, the receipt is read only under the lock.
- P2 `flock -E` is util-linux only: removed; flock's own timeout status is reported.
- P3 Windows `native_version` keeps only the first stdout line (runtime_install_windows.rs, #4770's
  file): follow-up, not changed here.
- Suspicion that tests lock the real home's npm lock: local update scripts run with HOME set to the
  test's runtime home (`runtime_command`), so they lock the test's file.

