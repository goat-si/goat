# Win11 25H2 landmine audit, wave 3

## Goal
Decide the 15 rows of `docs/design/windows-landmine-audit.md` still `unknown` after #4877 and #4890 by live, non-destructive runs on Windows 11 25H2, and fix the real Windows bugs red-first without touching `crates/goat2-host-core/src`.

## Baseline & Audit Evidence
Baseline `origin/goat2` `32c2eb4c6e`. Windows 11 25H2 build 26200, ko-KR, rustc 1.95.0, Node 22.14.0, Windows PowerShell 5.1; PowerShell 7.7.1 and Node 26.12.1 (the bundled server Node, SHA-256 checked) unpacked into the lane scratch folder, not installed. Every probe ran in scratch; installer runs used a probe copy without the user Path registry write and a fake `goat2-host.exe` that records its argv.

- Measured: Get-Command `-CommandType Application,ExternalScript` ranks npm's `codex.ps1` above `codex.cmd`; `where.exe` lists `.cmd` first; cmd.exe and PowerShell start `tool.exe` over a `tool.cmd` sibling.
- Measured: a Windows PowerShell 5.1 or 7.7.1 caller with `Set-StrictMode -Version Latest` makes the installer fail with PropertyNotFoundStrict in place of its own host status message.
- Measured: `std::path::absolute` drops trailing spaces and dots (`my data ` -> `my data`); `std::fs::canonicalize` returns the on-disk case, also in a case-sensitive folder.
- Measured: std `Command` starts App Execution Aliases (`winget` exit 0; `python` Store stub exit 9009).
- Measured: 60 encoded PowerShell commands through Git Bash `bash -c` print the same bytes as through cmd.exe.
- Measured: `startIndependentWindowsHelper` started outside GOAT's job leaves the launcher and the helper without a console window.
- Measured: cmd.exe from a UNC cwd runs a `.cmd` editor shim in `C:\\Windows` with its arguments intact.
- Measured: 50 `process.exit(0)` with pending fetches and an open socket exit 0 on Node 22.14 and 26.12.1.
- Read: the terminal and shortcut matchers skip AltGraph text; main forwards only page-first shortcuts without Alt.

## Decisions
- The Windows provider diagnosis asks for applications only: goat2-host never starts a `.ps1`, and the PATHEXT hit is what it and CreateProcess start. Following foreign `.cmd` shims the way `windows_program.rs` does is left as fix forward.
- The installer turns StrictMode off in its own scope; the SSH install never sets it, so only hand-run strict callers change.
- AltGr stays `unknown`, narrowed: typing in GOAT is safe by source, and the computer-use global hotkey needs a live AltGr keyboard; adding an AltGr layout would change the user's input settings.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_win11-landmine-wave3` | Win11 landmines wave 3 thread | this wave, base `32c2eb4c6e`; C-Gate on `cec2cf74c4` | tip in the PR (2026-12-10) |

## Verification
On Win11 25H2 at the branch head:
- Red first: `the_windows_provider_diagnosis_reports_what_goat2_host_can_start` failed before the fix (reported `codex.ps1`) and passes after; `scripts/release/install-script-strict-mode.test.ts` failed before (PropertyNotFoundStrict) and passes after; `install-script-data-dir.test.ts` still passes.
- `cargo test -p goat2-host-service --lib`: 403 passed, 0 failed, 1 ignored. `cargo check --workspace --all-targets`: exit 0. `cargo clippy -p goat2-host-service --all-targets --no-deps -- -D warnings`: clean. `cargo fmt -p goat2-host-service --check`: clean. `pnpm check:ratchets`: pass. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings (Node 22.14 needs `--experimental-strip-types`). `crates/goat2-host-core/src`: untouched (0 net lines).
- C-Gate (codex, xai/grok-4.7, xhigh, read-only, on `cec2cf74c4`): PASS, no P0/P1. Fixed before the PR: the AltGr row went back to unknown, narrowed to the computer-use `Control+Alt+.` global hotkey (P2; main's preview forwarding has its own AltGr guard); ps51-vs-7-split passes for the server installer and the remote probe only (P3); the preflight cell on console hiding (P3).

NOT RUN: a real sshd (Git Bash or cmd DefaultShell); a packaged-app update and editor launch; a live AltGr keyboard; `pen/install/install.ps1` under PowerShell 7; the built engine-helper and forge-helper; a Node install while a host runs.