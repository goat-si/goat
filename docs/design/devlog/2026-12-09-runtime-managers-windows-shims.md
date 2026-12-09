# Runtime managers, Windows shims and missing runtime targets (#4770)

## Goal
Fleet Updates classifies every runtime install by who really owns it, on POSIX and Windows, and
shows grok and omo. Built on #4782 (`9463f56264`); base `origin/goat2` `b7d7708e91`.

## Scope
Only `crates/goat2-host-service/src/service/runtime_install.rs`, `runtime_install_windows.rs` and
their test files. Parts of #4770 that live elsewhere stay with their lanes and are listed under Open.

## Baseline & audit evidence (inferred from reading code at `b7d7708e91`)
- POSIX probe `emit` (runtime_install.rs:253-303) classifies by `realpath`; a pnpm `add -g`
  wrapper script under `PNPM_HOME` (`~/Library/pnpm`, `~/.local/share/pnpm`) resolves to itself.
- POSIX `classify` (runtime_install.rs:921-928) runs `npm_kind` before `managed_elsewhere`, so
  `Cellar/<f>/<v>/libexec/lib/node_modules`, `/nix/store/..`, `~/.volta/tools/image/packages/..`
  and `X.app/Contents/../lib/node_modules` become npm installs or npm refusals.
- OpenCodex npm discovery (runtime_install.rs:338-349) strips `npm-cli.js` from npm's real path:
  Homebrew's npm gives `Cellar/node/<v>`, never `/opt/homebrew`.
- Remote probe (runtime_install.rs:221-225) looks for `goat2-host` only on PATH and in `~/.local/bin`.
- Windows `npm_facts` (runtime_install_windows.rs:432-467) compares raw `npm prefix -g` output with
  the prefix; junctions (nvm-windows `C:\nvm4w\nodejs`, fnm) and 8.3 names never match.
- Windows `npm_candidates` (:351-380) looks for `npm-cli.js` only beside the PATH `node.exe`:
  Scoop/WinGet/Volta/Chocolatey/mise shims have none.
- Windows `managed_elsewhere` (:106) refuses every `/mise/` path, also mise Node's own globals.
- Windows `path_hits` (:222-241): `PATHEXT=.PS1;.CMD` picks npm's `.ps1`; PATH entries are not
  trimmed; the first `.cmd` wins although std starts a later `<name>.exe`
  (`goat2-engine-acp/src/windows_shim.rs` `resolve`).
- Windows `classify` (:167-181) knows only `.local/bin/claude.exe`; Windows `SelfUpdating` drops
  `codex_home` (:634-641); `current_version` (:702-714) reads package.json without the shim.
- `grok`/`omo` missing from `RUNTIME_PROGRAMS`, `runtime_for_driver`, `npm_package`
  (packages from `goat2-host-engines` install_recipes.rs: `@xai-official/grok`, `omo-ai`).
- Vendor layouts read 2026-12-09: Codex install.ps1 (`%CODEX_HOME%\packages\standalone\releases`,
  visible bin is a junction), agy install.ps1 (`%LOCALAPPDATA%\agy\bin\agy.exe`), x.ai install.sh/ps1
  (`~/.grok/bin` -> `~/.grok/downloads`, also installs `agent`), omo install.sh/ps1
  (`~/.local/bin/omo`), opencode install (`~/.opencode/bin`). No documented self-update command for
  grok or omo.

## Plan
1. POSIX pnpm: `emit` reads a small `#!/bin/sh` cmd-shim wrapper (`basedir=` line, last
   `"$basedir/<rel>" "$@"`), resolves `<cmd dir>/<rel>` and reports that as the real path, so the
   pnpm rules apply (OpenCodex -> pnpm package; others -> "installed with pnpm"). `PNPM_HOME`-shaped
   paths left unparsed are refused as pnpm.
2. POSIX order: a `foreign_manager` check (Nix, mise except `mise/installs/node/`, Volta, Homebrew
   Cellar/Caskroom, .app bundles, asdf/nodenv shims and non-Node asdf tools, vite-plus, yarn global,
   cargo, uv tool, pipx, pnpm) runs before the npm/bun/pi-migration kinds; bun's generic refusal stays
   after `bun_kind`. Same for OpenCodex.
3. OpenCodex npm prefix from `npm prefix -g` (path stripping only as fallback).
4. Probe also tries `/opt/homebrew/bin/goat2-host` and `/usr/local/bin/goat2-host`.
6. Windows: canonicalize reported and own prefix before comparing; npm candidates from node.exe's
   real path, Scoop `.shim` `path =`, and (async) `node -p process.execPath`; mise Node exempt.
7. Windows PATH: trimmed entries; `.ps1` hit -> sibling `.cmd`; first `<name>.exe` on PATH becomes
   the PATH candidate (std's rule) with earlier shims listed as other copies.
8. Windows kinds: Codex standalone (`/packages/standalone/`, CODEX_HOME passed), agy
   (`/agy/bin/agy.exe`), OpenCode (`/.opencode/bin/opencode.exe`), Claude by real path
   (`/.local/share/claude/`, `/claude/versions/`); native updates only for an `.exe` command.
9. Windows `current_version` fails when the npm command is gone.
10. grok/omo registered (program, driver, npm package); native installs refused naming the vendor
    installer; a Cursor `agent` that is Grok's is refused as such.

## Plan audit (Terra xhigh, round 1: CHANGES, all folded)
- P1 pnpm before OpenCodex: pnpm stays out of the early manager check (`foreign_manager`); a proven pnpm
  OpenCodex keeps its pinned update, other pnpm installs are refused after the npm/bun kinds.
- P1 std's exe lookup: `launch_order` puts the first `<name>.exe` on PATH, else in std's own folders
  (`goat2_engine_api::windows_installs::std_native`, `host_std_folders` on Windows), first.
- P2 cmd-shim parsing: every `exec` branch is read (`$basedir`, `$basedir_win`, absolute, progArgs);
  branches naming different targets are not followed; fixtures use pnpm 9 and pnpm 10 wrappers.
- P2 fnm: substitution dropped (it could pin a stale Node); the record refresh is runtime_locations'.

## Verification (observed 2026-12-09, Linux)
- Red first: with both source files at `b7d7708e91` and the new tests, 10 new tests FAILED, 38 passed
  (`launch_order` test left out: new API). The shebang-flag cmd-shim test passed on base too: the parser
  already handled flags; the test stays as a guard.
- `cargo test -p goat2-host-service --lib`: 554 passed, 1 ignored. `cargo test -p goat2-host --test
  fleet_updater_parsers`: 1 passed. `cargo clippy -p goat2-host-service --all-targets -- -D warnings`: 0.
  rustfmt check: 0. `pnpm check:ratchets`: pass. `python3 scripts/v1-lift.py --check`: 0 problems.
- NOT RUN: Windows host run of the Windows probe (tests run the path rules on Linux; `path_hits_survive_an_unmatched_quote` is cfg(windows)).

## C-Gate (Terra xhigh) round 1 on b5c75e05a7: CHANGES, all folded
- P1 cmd-shim parser followed a conditional wrapper (`exec /other/program "$@"` branch skipped, any
  `basedir=` accepted): now only cmd-shim's own `basedir` lines count and every `exec` must name a
  `$basedir`/`$basedir_win`/absolute target before `"$@"`. Red: with the round-1 awk the new `pi`
  negative fixture was taken for the npm package (test FAILED); passes now.
- P2 `.ps1` -> `.cmd` disagreed with `windows_shim::resolve` (stops at `.ps1`): the hit stays `.ps1`
  and is refused naming PATHEXT.
- P2 `process.execPath` ran only without any static npm: now every node.exe hit with no readable npm is
  asked; mixed PATH (Volta shim, then a regular Node) test added.
- Gates after: lib 554 passed / 1 ignored, fleet_updater_parsers 1 passed, clippy -D warnings 0, rustfmt 0.

## C-Gate (Terra xhigh) round 2 on 235ea445cd: CHANGES (one P1), fixed; no third round
- P1 an `exec` inside an inline conditional (`if ..; then exec /other "$@"; fi`) was not examined: the
  parser now skips comments and rejects any mid-line `exec`, any `basedir=` cmd-shim does not write,
  and `eval`/`source`/`.`. Red: with the round-2 awk the new inline `omo` fixture was followed (test
  FAILED); passes now. mawk and nawk: the pnpm 9 wrapper is followed, the inline one rejected.
- Round 2 confirmed the `.ps1` refusal and the per-hit `process.execPath` fixes.
- Gates after: lib 554 passed / 1 ignored, fleet_updater_parsers 1 passed, clippy -D warnings 0,
  rustfmt 0, ratchets pass, v1-lift 0 problems, discipline 0.
- NOT RUN: gawk/BSD awk/busybox runs of CMD_SHIM_AWK (POSIX constructs only); the Windows probe on a
  Windows host.

## Verification floor (C3)
Red-first unit/fixture tests per item; `cargo test -p goat2-host-service runtime_install`,
`cargo test -p goat2-host --test fleet_updater_parsers`, clippy `-D warnings`, fmt,
`pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts`.

## Open (other lanes / files)
- `fleet_latest.rs` latest feed for grok/omo (#4769): rows appear without a latest version until then.
- `live_backend.rs` `runs_ocx` for `ocx.cmd` (#4769); `fleet_updater.rs` `member_apply` force (#4768).
- `goat2-engine-acp` `windows_shim.rs` PATHEXT `.PS1` and shebang parsing; fnm record refresh in
  `runtime_locations.rs` / `shell_environment.rs`.
