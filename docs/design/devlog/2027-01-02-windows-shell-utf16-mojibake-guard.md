# 2027-01-02 — Windows Shell & Encoding Pack (L1-P1-14)

## Scope

- Owned files:
  - `crates/goat2-sandbox/src/windows_launch.rs`
  - `crates/goat2-sandbox/src/windows_launch_shell.rs`
  - `crates/goat2-sandbox/src/windows_launch_tests.rs`
  - `crates/goat2-host-projects/src/encoding_guard.rs`
  - `crates/goat2-host-projects/src/encoding_guard_tests.rs`
  - `crates/goat2-host-projects/src/windows_shell.rs`
  - `crates/goat2-host-projects/src/windows_shell_tests.rs`
  - `crates/goat2-host-projects/src/projects/scripts/runner.rs`
  - `crates/goat2-host-projects/src/projects/scripts/mod.rs`
  - `crates/goat2-host-projects/src/lib.rs`
- Disjointness preserved: zero edits to `crates/goat2-host-terminal/src/terminal/`, `crates/goat2-sandbox/src/launch.rs`, or `crates/goat2-host-core/src/`.

## Design Decisions

1. **Git Bash env-var command transport**: Commands at or above 4,096 bytes or containing backslashes/newlines switch from `-c <cmd>` argv to `-c '__goat2_cmd="$GOAT2_BASH_CMD"; unset GOAT2_BASH_CMD; eval -- "$__goat2_cmd"'` with `GOAT2_BASH_CMD` populated in the child environment block. Short simple commands remove any inherited `GOAT2_BASH_CMD`. Wired in both `crates/goat2-host-projects/src/windows_shell.rs` (and `projects/scripts`) and `crates/goat2-sandbox/src/windows_launch_shell.rs` (called from `windows_launch.rs`).
2. **Store WSL alias skip & System32 PowerShell**: `is_windows_apps_bash_stub` rejects any `WindowsApps\bash.exe` / `WindowsApps\bash` alias path (case-insensitive, slash/backslash/verbatim normalized) during `discover_git_bash` and in `windows_launch::checked_program`. `resolve_windows_powershell` resolves strictly via `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe` (falling back to `%WINDIR%`, then `C:\Windows`).
3. **Windows command settlement**: `run_windows_shell_command` and Windows `projects::scripts::run_shell_script_with_env` spawn with piped `stdout` and `stderr`, decode both concurrently via `StreamingOutputDecoder` / `StreamingDecodedLineSplitter`, and settle only after shell exit AND both stdout/stderr EOF (bounded by exit drain timeout and killing the child on timeout).
4. **Streaming UTF-16LE/BE decoder**: Detects `FF FE` / `FE FF` / `EF BB BF` BOMs and BOM-less NUL-byte interleaving across arbitrary chunk splits, preserving odd-byte (`pending_byte`), surrogate-pair (`pending_high_surrogate`), and multi-byte UTF-8 (`utf8_pending`) carryover so newlines split across odd-byte boundaries never misalign subsequent code units.
5. **Baseline-relative mojibake & U+FFFD guard**: Two-pass reverse-Windows-1252 scanner counts single mojibake, double mojibake, and `U+FFFD` replacement characters relative to the pre-edit file baseline (`saturating_sub`) with a false-positive guard for natural uppercase accented letters followed by closing punctuation (`“CAFÉ”`, `“GÅ”`). Untouched pre-existing damage yields `Clean`; destructive new corruption (double mojibake, `U+FFFD`, >= 2 single mojibake, or single mojibake corrupting a prior non-ASCII character) yields `Refuse` before modifying disk; a single isolated new mojibake token yields `Warn`.

## Verification Log

- `cargo fmt -p goat2-sandbox -p goat2-host-projects` — clean.
- `cargo clippy -p goat2-sandbox -p goat2-host-projects --all-targets -- -D warnings` — 0 warnings, 0 errors.
- `cargo test -p goat2-sandbox --lib` — 157 passed, 0 failed.
- `cargo test -p goat2-host-projects --lib encoding_guard` — 6 passed, 0 failed.
- `cargo test -p goat2-host-projects --lib windows_shell` — 7 passed, 0 failed (real Windows >10 KB Git Bash env transport, WindowsApps exclusion, System32 PowerShell UTF-16LE stream decode, Windows `run_shell_script` exit + stdout/stderr EOF settlement).
- Full `cargo test -p goat2-host-projects --lib` — 166 passed; 3 pre-existing Windows failures in unrelated legacy conversation import tests.
- Ratchet companion checks (`mcp-catalog-codegen --check`, `generate-feature-index --check`, `audit-unwired-seams`, `check-perf-guards`, `check-regex-linear`) — all exit 0.
- `NOT RUN:` full workspace tests (`cargo test --workspace`) on this Windows host; verified via Stage 1 CI (`PR Fast Gate` + `Repo Ratchets & Bloat Gate`).
