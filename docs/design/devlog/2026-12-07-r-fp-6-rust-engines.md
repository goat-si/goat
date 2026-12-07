# 2026-12-07 R-FP-6: npm shims, PATH casing and BOM JSON in the Rust engines

Lane `goat2_r_fp_6_rust_engines`, fuck-powershell R-FP manifest batch 6 (P1 Rust engines, corpus `328df8a`).
Base `fb6fe139a9`.

## Traps and fixes

- **npm-global-install-is-only-shims.** `npm i -g <pkg>` on Windows leaves only `<name>`, `<name>.cmd` and
  `<name>.ps1` on PATH; std appends only `.exe` to a bare name, so SDK (Pi) and ACP agents installed by npm read
  as missing, and a full `.cmd` path ran through `cmd.exe`. New pure module `windows_shim.rs` (carried
  byte-identical in `crates/goat2-engine-sdk/src` and `crates/goat2-engine-acp/src`) reads npm's cmd-shim
  (npm 7+) and starts what it starts: the native `.exe` it names, or `node.exe` (beside the shim, else the first
  absolute PATH folder) with the JS entry as the first argument. Only absolute PATH folders are searched; targets
  with `..`, `%` or `:` and non-Node interpreters are refused; anything unrecognised is left to std as before.
  Wired through SDK `Launch::program_and_lead_args` and ACP `process::resolve_launch` (agent spawn, probes,
  Grok initialize/login/skills).
- **env-path-vs-PATH-casing.** Windows reports the inherited variable as `Path`. SDK/ACP `Launch::child_var_with`,
  ACP `child_environment_from`, `probe_support::env_get_for` and the probe call sites now match names
  case-insensitively on Windows; `registry/command_path::with_preferred_path` drops other casings on win32, where a
  kept `Path` sorted after the new `PATH` and its stale value won in the child's environment block.
- **windows-utf8-bom-json-parse.** Claude `skills_budget` `Budget::read` drops a leading U+FEFF (plugin
  manifests, settings json5, SKILL.md front matter); ACP Antigravity `active.json`/release record and Grok
  `auth.json` too.

## Verification (ae25b9f9bd)

- `cargo test -p goat2-engine-sdk -p goat2-engine-acp -p goat2-engine-claude`: 62 test binaries, 0 failed.
- `cargo clippy -p goat2-engine-sdk -p goat2-engine-acp -p goat2-engine-claude --tests -- -D warnings`: clean.
- `pnpm check:ratchets`: pass.
- Red proof: reverting each casing/BOM fix line fails its test (ACP 5, SDK 1, Claude 1); the shim module is new
  behaviour (before, non-Unix `resolve_program` handed std the bare name).
- NOT RUN: Windows-target build and tests (no Windows target on the Linux lane machine); left to the lidge
  Windows cross-check.
## Terra review

- r1 (ae25b9f9bd): REQUEST_CHANGES. P1: a bare name followed a `.cmd` in an earlier PATH folder over an `.exe` std
  would have started later (a writable earlier folder could take over the launch). P1: Grok login, now able to start
  `node.exe`, skipped the `NODE_OPTIONS` inspector scrub. P2: registry package-manager runs still handed `npm.cmd`
  to std's batch launcher.
- Fixed in af4c664304: a bare name is changed only when std would find no `<name>.exe` in any PATH folder or its own
  folders (program folder, system folders, host PATH); regression test `an_exe_std_would_start_is_left_to_std` (red
  with the guard removed); grok login scrubs inspector options; `registry/install.rs` `run_command` uses
  `resolve_launch`. Tests and clippy re-run green.
- r2 (af4c664304): REQUEST_CHANGES. P1: an absolute `agent.cmd`/`agent.ps1` was followed even when std would start
  `agent.cmd.exe`/`agent.ps1.exe` (Rust's Windows `resolve_exe` tries `<path>.exe` first). P2: npm's own `npm.cmd`
  picks its script through `%NPM_CLI_JS%` after running Node, so registry manager runs still use `cmd.exe`.
- Fixed in 3e805f8af1: an absolute path whose `<path>.exe` exists stays std's (test red with the guard removed); the
  `install.rs` comment now says `npm.cmd` still runs through `cmd.exe` (P2 fixed forward by documenting it; following
  npm's own launcher would mean running Node to pick the script).
- Owner rule (2026-12-07): at most two Terra rounds, all local; real-Windows proof on `DESKTOP-7ITA50E` replaces a third
  round.
## Real Windows (DESKTOP-7ITA50E, cee359a244)

- Live npm shim proof (temporary `tests/rfp6_live.rs`, real `npm install -g --prefix` of a `#!/usr/bin/env node` bin):
  1/1 passed. Covered: the bare name and absolute `.cmd`/`.ps1` resolve to `node.exe` + `cli.js`; args `a`, `b c` arrive
  exactly; a later-PATH `rfp6-echo.exe` and a `<path>.cmd.exe` keep std's launch.
- `cargo clippy ... --tests -- -D warnings`: exit 101 at base and branch alike; 25 common diagnostics, 0 new on the branch.
- `cargo test -p goat2-engine-sdk -p goat2-engine-acp -p goat2-engine-claude --no-fail-fast`: ACP lib 446/446; 107
  failures, all 107 also fail by name at fb6fe139a9 (pre-existing Windows failures, including 5 Claude auth tests).

## Rebase onto origin/goat2 (owner 2026-12-07, before the single PR push)

- Rebased onto 69b758f1c2 without conflicts. There `rust-file-lines-over-1000` was already 251/250, so the branch moves
  `probe_grok.rs` tests into `probe_grok_tests.rs` (852 lines) and the SDK spawn-safety tests into
  `process_spawn_safety_tests.rs` (`process.rs` 831 lines): 250/250.
- Re-verified after the rebase: cargo test sdk/acp/claude (62 binaries, 0 failed), clippy `-D warnings` clean,
  `pnpm check:ratchets` pass.
