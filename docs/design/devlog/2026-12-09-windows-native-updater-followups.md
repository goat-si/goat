# Windows native updater follow-ups (WIN-1, DESKTOP-7ITA50E)

## Goal
Run the updater-area suites on a real Windows 11 host (24H2, build 26100, Windows PowerShell 5.1)
at `origin/goat2` `7cc3109adb` and fix what fails only there, plus two Windows follow-ups left by
#4770 and #4796 (#4769).

## Baseline on Windows (origin/goat2 7cc3109adb, before any change)
- `cargo test -p goat2-host-service --lib`: 366 passed, 4 FAILED, 1 ignored. All four are
  Windows-only (Linux/macOS CI is green):
  - `config::tests::serve_is_a_service_that_ignores_stdin_and_the_bare_command_is_app_owned`:
    `service activate --data-dir /tmp/x` is made absolute by `systemd::parse_args`
    (`C:\tmp\x` on Windows); the test compared the raw `/tmp/x`.
  - `config::tests::update_command_wires_signed_ed25519_updater_and_fails_closed_on_missing_keys` and
    `service::updater::tests::signed_cli_update_end_to_end_verifies_ed25519_and_replaces_binary`:
    `load_keyring_from_file` (#4762) refuses a keyring other accounts can write. The tests made the
    temp keyring owner-only on Unix only; on Windows it inherited the temp folder's ACL. This host's
    `%TEMP%` grants Modify to `CodexSandboxUsers` and three other SIDs, so the product check was
    right and the fixture was not private.
  - `service::windows_stable::tests::a_junction_points_repoints_in_place_and_is_removed_alone`
    (`cfg(windows)`): #4763 made an empty plain folder at the link read as nothing (an older build's
    leftover); the test still expected an error for an empty folder.
- Windows-only `dead_code` warning: `service::activate::Plan` is used only by `cfg(unix)` code, so
  `cargo clippy -D warnings` failed on Windows.
- `cargo test -p goat2-engine-acp --lib windows`: 18 passed. `cargo test -p goat2-engine-api`:
  84 + 3 passed. `cargo test -p goat2-engine-sdk --lib windows_shim`: 6 passed.

## Changes
1. **Native `--version` reads like the POSIX probe** (`runtime_install_windows.rs`, #4796 review
   P3). `native_version` kept only the first non-empty stdout line, so a CLI printing a banner first
   read as "it printed no version". The probe's version text is now the POSIX probe's transform
   after #4796 (`head -n 5 | tr '\t\r\n' '   '`, then trimmed; blank lines count); helper
   `version_lines`. `current_version` (the read after an update) returns all of stdout, as the POSIX
   `version_command` does, so #4796's reader sees every line (a `{"version":..}` line included).
2. **PATHEXT `.PS1` before `.CMD`** (`windows_shim.rs` audit, #4770 open item). A bare program name
   found npm's `<name>.ps1` first; `resolve` returned None, and std, which looks only for
   `<name>.exe`, failed, so an installed npm CLI did not start. The `.ps1` hit is now followed through
   the npm `.cmd` (or `.CMD`) beside it, as an absolute `.ps1` path already was; a `.ps1` without
   npm's cmd-shim beside it stays std's. Both byte-identical copies (goat2-engine-acp,
   goat2-engine-sdk) changed. The updater's `path_hits` (`runtime_install_windows.rs`) agrees: a
   `.ps1` hit is the sibling `.cmd` only when that is an npm cmd-shim whose target exists; otherwise
   the `.ps1` stays and is refused naming PATHEXT. (#4770 C-Gate r1 kept `.ps1` hits only because
   the launcher stopped there.)
3. **Windows-only test fixes**: the activate test compares `std::path::absolute("/tmp/x")`; the two
   keyring fixtures use `goat2_engine_api::private_fs::restrict_file` on every OS; the junction test
   asserts an empty folder reads as nothing and is replaced by `point` (#4763), and a folder with a
   file is refused.
4. `activate::Plan` and its `PathBuf` import are `cfg(unix)`.
5. After merging `origin/goat2` `6464016726` (#4791, #4793, #4796), three more Windows-only gate
   failures from that code: `updater_fence_tests`'s systemd-run test passes `/data/auto-update.log`,
   which is not absolute on Windows, so it is `cfg(unix)` (systemd only); `auto_update.rs`
   `placement_here` had an unused `mut` on Windows; `update/activation_tests.rs` `age` and its
   imports are used only by unix tests. All three failed `cargo test`/`clippy -D warnings` here.

## Review rounds (Grok 4.7 xhigh)
- A-Gate (plan audit) on f5420ff9cb: approach sound; P2 match the probe's transform exactly and
  give `current_version` all of stdout; P2 `path_hits` must take the sibling only when the launcher
  would start it; P3 the junction test should `point` an empty leftover. All folded.
- C-Gate round 1 on f5420ff9cb: APPROVE; P3 the launcher should also try `.CMD` (folded); P3 the
  POSIX-probe citation was ahead of base (true after merging #4796).
- Red for the fold: with round-1 code and the new tests, `a_version_under_a_banner_line_is_kept`
  (`"Tool CLI v1.2.3"`), `powershell_first_pathext_...` (took a non-npm/targetless `.cmd`) and
  `a_ps1_first_pathext_...` in acp (`.CMD` only: None) FAILED; the empty-leftover `point` step is a
  guard of unchanged #4763 code (passes on both).
- `rust-file-lines-over-1000` ratchet: `runtime_install_windows.rs` reached 1019 lines, so the
  `--version` helpers moved to `runtime_install_windows_version.rs` (995 lines left; ratchet 230/230).
- C-Gate round 2 on 0a7f387232 (and 234dcf33ec): APPROVE; P3 an absolute `.ps1` path now also
  reads a `.CMD` sibling (red first: None), P3 test comment. Folded.

## Verification (observed on DESKTOP-7ITA50E, Windows 11 26100, 2026-12-09)
- Red first: with the new tests and `version_lines` reduced to the old first-line rule, and the
  shim/`path_hits` unchanged: `a_version_under_a_banner_line_is_kept` FAILED (`"Tool CLI"`),
  `powershell_first_pathext_is_refused_and_padded_path_entries_are_folders` FAILED (hit `codex.ps1`),
  `a_ps1_first_pathext_follows_the_cmd_npm_wrote_beside_it` FAILED in acp and sdk (None). The four
  baseline failures above were red on base. All pass after.
- `cargo test -p goat2-host-service --lib`: 371 passed, 0 failed, 1 ignored on 7cc3109adb; after the
  merge of `origin/goat2` 6464016726 and the review fold: 398 passed, 0 failed, 1 ignored.
- `cargo test -p goat2-engine-acp --lib`: 478 passed. `cargo test -p goat2-engine-sdk --lib`: 93
  passed. `cargo test -p goat2-engine-api`: 84 + 3 passed.
- `cargo clippy -p goat2-host-service -p goat2-engine-acp -p goat2-engine-sdk -p goat2-engine-api
  --all-targets -- -D warnings`: 0. `cargo fmt -p <same> --check`: 0 (`cargo fmt --all --check`
  hits Windows' command-line limit, os error 206).
- `apps/desktop/src/updates/desktopUpdateBackend.windows.test.ts`: 5 passed.
- `scripts/release/install-script-trust.test.ts` (install-goat2-server.ps1) with
  `GOAT2_PWSH=powershell.exe` (5.1): all passed, none skipped; with publish-release and
  fetch-server-runtime, 21 of 22 passed. The failure is fetch-server-runtime's layout case, which
  spawns a `zip` CLI Windows does not ship (fixture dependency, unchanged).
- NOT RUN: `go test ./...` in `pen/` (Go is not installed on this host).
- `node scripts/check-discipline.ts origin/goat2`: 0 findings.
- `python3 scripts/v1-lift.py --check` (WSL Ubuntu on the same tree; the script joins paths with
  `\\` on Windows): 1571 lifted, 228 bridges, 68 externals, 0 problems.
- `pnpm check:ratchets` on Windows: every ratchet at or under its ceiling, MCP catalog codegen and
  unwired seams pass. Its `scripts/lib` self-test stage fails on this host for reasons outside this
  change (Node 22.14 here vs 26 in `engines`; `asc-testflight` fixtures expect POSIX paths), so for
  this measurement only that stage was skipped. NOT RUN on Windows: the `scripts/lib` stage green.

