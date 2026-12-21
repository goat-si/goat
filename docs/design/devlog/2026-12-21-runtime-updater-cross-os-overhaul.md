# Cross-OS Runtime Updater Overhaul (Windows OpenCodex, Package Managers, Diagnostics & Stale Failure Clearing)

Branch `feat/runtime-updater-windows-ocx-and-package-managers` off `origin/goat2@d3f8201e02`.
Class C4: touches runtime classification, probe scripts, package manager and native updater invocation across Unix and Windows, failure classification, and automatic-update failure reconciliation. Strictly scoped to `crates/goat2-host-service/src/service/` (`+0L` in `crates/goat2-host/src/` and `crates/goat2-host-core/src/`, no contract or dependency changes).

## Fleet-Observed Gaps & Fixes

1. **Windows OpenCodex updater + sibling shim deduplication + write-permission probe (`runtime_install_windows*.rs`, `fleet_updater/live_backend*.rs`, `runtime_update_failure.rs`):**
   - Windows npm OpenCodex installs (`AppData\Roaming\npm\ocx.cmd` or sibling extensionless `ocx`) now classify as `InstallKind::WindowsNpm` (`@bitkyc08/opencodex@<version>` with `--include=optional`), avoiding the Windows `ocx update` service-refresh hang while preserving exact-version pinning and Home-first ordering.
   - `runs_ocx` and `opencodex_role_windows` now recognize `ocx.cmd` and resolve `.cmd` shims natively via `windows_shim::resolve_on_host` (no `cmd.exe`), so Home/Child role checks succeed on Windows npm OpenCodex installs.
   - Sibling npm shim pairs in the exact same directory (`AppData\Roaming\npm\ocx` and `ocx.cmd`) are deduplicated as one install (`resolve_windows_npm_shim`, `same_windows_npm_shim_pair`) and never shadow each other.
   - Standalone native `ocx.exe` installs classify as `InstallKind::OpenCodexPackage { installer: "native", npm_prefix: None }` and run native `ocx.exe update --plan --json --version <v>` (60s bound) followed by `ocx.exe update --yes --json --version <v> --expect-plan <token>`.
   - Real atomic temp-file write probe (`dir_writable` / `npm_prefix_writable`) checks prefix writability before running npm without touching `metadata().permissions().readonly()` on directories (which false-positives on Windows).
   - `runtime_update_failure::needs_person` no longer mislabels Windows `EPERM` file-lock errors (e.g. `EPERM: operation not permitted, unlink/rename` on a Windows drive path or `.exe` / OpenCodex Desktop) as `"This user cannot write the install folder (EACCES)"`.

2. **Vite+ (`vp`) managed CLIs (Unix + Windows):**
   - Probe detects Vite+ installs under `~/.vite-plus/`, `~/.local/share/vite-plus/`, and Windows `%USERPROFILE%\.vite-plus` / `%LOCALAPPDATA%\vite-plus`, locates the verified `vp` executable, and reads `package.json` `"name"`.
   - New `InstallKind::VitePlusGlobal { vp, package }` updates via `<vp> install -g <pkg>@latest` (or `<pkg>@<version>` for OpenCodex) with explicit `sh_quote` on POSIX and native `vp.exe` on Windows. Deprecated `@mariozechner/pi-coding-agent` and mismatched package names stay refused.

3. **Homebrew (`brew upgrade`) formula vs. cask resolution:**
   - Probe resolves `brew` beside the Homebrew prefix (`<prefix>/bin/brew`, else login PATH) when `real` sits in `Cellar/<formula>/<ver>/...` or `Caskroom/<cask>/<ver>/...`.
   - New `InstallKind::Homebrew { brew, name, cask }` runs `brew upgrade --cask <cask>` for Caskroom installs (e.g. `grok-build`, never the unrelated `grok` formula) and `brew upgrade <formula>` for verified Cellar formulas, with `HOMEBREW_NO_AUTO_UPDATE=0` and `NONINTERACTIVE=1`.
   - Strict `is_valid_homebrew_name` validation blocks flags (`-...`), `..`, and non-token characters. OpenCodex under Homebrew remains refused because Homebrew cannot pin exact Home-first versions.

4. **Bun global (`~/.bun/bin`) managed CLIs (Unix + Windows):**
   - POSIX probe now detects Bun globals even when the provider recorded the resolved real path inside `~/.bun/install/global/node_modules/...`, and extracts the top-level package dir after `install/global/node_modules/` so nested platform sub-packages (e.g. `opencode-ai/node_modules/opencode-darwin-arm64`) resolve to the parent global package's `package.json`.
   - Added Windows Bun global detection, classification (`InstallKind::BunGlobal`), native `bun.exe add -g` updates with `BUN_INSTALL`, and `package.json` post-update version verification.

5. **OpenCodex npm global prefix mismatch:**
   - When OpenCodex lives under a verified writable `<prefix>/lib/node_modules/@bitkyc08/opencodex/` whose `npm prefix -g` reports a different global prefix (e.g. `~/.npmrc` `prefix=~/.local` while `ocx` lives in a sibling Node installation), `classify_opencodex` now falls back to `InstallKind::NpmGlobal` (`npm install -g --prefix <owning_prefix> --include=optional --allow-scripts=@bitkyc08/opencodex @bitkyc08/opencodex@<version>`) instead of refusing. Unwritable prefixes still refuse cleanly. <!-- # discipline-allow: no-disk-rule-break quoted runtime updater command, not a workspace repo install instruction -->

6. **xAI `grok` and standalone `omo` native self-updaters:**
   - Native `grok` (`~/.grok/...`, `C:\...\.grok\bin\grok.exe`) and standalone `omo` (`~/.local/bin/omo`, `C:\...\.local\bin\omo.exe`) classify as `InstallKind::native(&["update"])`, running their built-in `grok update` / `omo update` without remote `curl | bash` or `irm | iex`.

7. **Cursor auth failure & Grok `agent` fallback + OpenCode ANSI / empty-stdout diagnostics:**
   - `runtime_update_failure::needs_person` matches Cursor auth failures case-insensitively (`[unauthenticated]`, `not authenticated`, `not logged in`, `authentication required`, `please sign in`), stopping pointless 3x retries immediately.
   - Grok collision detection (`is_grok_cli`, `is_grok_cli_windows`) also recognizes `agent-host*`, `@xai-official/grok`, and Grok `--version` banners, and both POSIX and Windows probes now also inspect secondary aliases (`cursor-agent`) so `working_candidate` selects a real Cursor Agent even when Grok owns `agent`.
   - `strip_ansi` removes ANSI CSI/OSC escape sequences before version parsing (`extract_version_text`, `version_triple`, probe output, Windows `version_lines`).
   - Exit-0 empty `--version` output is flagged (`VEMPTY` / `empty_version_exit_zero`) and surfaced in `install_snapshot` as `"returned empty version output (exit 0; the binary may be damaged or unsigned)"`.

8. **Stale `failed 3 times` failure clearing on re-check (`auto_update_runner.rs`, `fleet_updater.rs`, `check.rs`):**
   - `FleetUpdater` records `last_local_check` on every local check (including `member_report`).
   - `AutoUpdateRunner::clear_resolved_failures` prunes any `failures` / `gave_up_reasons` key whose probed local installed version is already `>=` the failed target version, clears `not_before_ms` / `last_failure` when empty, transitions stale red `Failed` (or failure-backoff `Waiting`) `last` state to `UpToDate`, and persists `auto-update.json` atomically. Called on both `AutoUpdateRunner::run_round` and `AutoUpdateRunner::state`.

## Security Boundaries Preserved

- Zero shell injection: all POSIX paths/specs/tokens go through `sh_quote`; Homebrew names are strictly validated (`[A-Za-z0-9@._+-]`, no leading `-` or `.`, no `..`).
- Zero `cmd.exe`, `sh`, or PowerShell `iex` on Windows runtime updates: every Windows updater launches a verified native `.exe` directly with `scrub_host_runtime_env` and `no_console_window`.
- Zero `curl | bash` or `irm | iex`: `grok` and `omo` use built-in self-update subcommands (`grok update`, `omo update`).
- OpenCodex Home-first exact version pinning preserved across npm, Windows npm, Bun, Vite+, and native `ocx.exe`; Homebrew OpenCodex remains refused; `ocx-child` remains never updated.

## Verification

- Red-first proof: 11 new tests failed on base `origin/goat2@d3f8201e02` before implementation for each exact fleet bug.
- `cargo fmt --all -- --check`: exit 0.
- `cargo clippy --locked -p goat2-host-service --all-targets -- -D warnings`: exit 0 (0 warnings).
- `cargo test --locked -p goat2-host-service runtime_install`: 72 passed, 0 failed.
- `cargo test --locked -p goat2-host-service --lib -- auto_update runtime_update_failure fleet_updater`: 148 passed, 0 failed, 1 ignored (pre-existing).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `NOT RUN:` live execution on Windows/macOS hosts (verified cross-platform via Unix + Windows unit tests on Linux); `node scripts/check-ratchets.ts` (workspace `node_modules` not installed on this runner; verified manually that zero new production Rust files exceed 1000 lines and `+0L` in `crates/goat2-host/src/` and `crates/goat2-host-core/src/`).
