# ELECTRON_RUN_AS_NODE leaks into agent shells (#4288 follow-ups)

## Goal
An Electron app or Electron CLI (VS Code `code`, Cursor, Slack, Obsidian, the GOAT app, electron-builder
scripts) started from any shell GOAT 2 gives an agent or a person opens normally. It never runs as Node
because GOAT handed that shell `ELECTRON_RUN_AS_NODE` (fuck-powershell case
`electron-run-as-node-leaks-into-electron-apps`). Follow-ups 1-3 of the #4288 audit (PR #4311, f3855a3cda).

## Baseline & Audit Evidence
Baseline `origin/goat2` f3855a3cda (2026-12-08).

- Inferred from code: `crates/goat2-engine-acp/src/agents/antigravity_auth.rs:588` @ f3855a3cda set
  `ELECTRON_RUN_AS_NODE=1` in the Antigravity runtime's environment, so every shell `agy` opens inherited it.
- Why it was set: the line is GOAT 1's `antigravityEnvironment` (`apps/server/src/provider/antigravityAuthSupport.ts:228`,
  history only "Initial commit"). GOAT 1's `BROWSER` sign-in helper ran on GOAT 1's own Electron binary with `-e`,
  which needs Node mode. GOAT 2 runs that helper on the real `node` from the host's PATH
  (`crates/goat2-host-engines/src/engine/acp.rs:2073` @ f3855a3cda), and `agy` 1.5.25 is a native (Go) binary that
  never reads or sets the variable (observed now: `strings` finds Go runtime symbols and no `ELECTRON_RUN_AS_NODE`).
  So nothing in GOAT 2 needs it there.
- Inferred from code: `crates/goat2-host-device/src/device/agent.rs:401`, `:425`, `:447` @ f3855a3cda: the
  agent-device shims exported the switch and the launcher passed it to the agent-device CLI, so the CLI's tools
  inherited it. The shim's `node` is always the real `node` on PATH (`crates/goat2-host-device/src/device/toolchain.rs:670`).
  The switch was GOAT 1 residue (GOAT 1 ran the CLI on the app binary).
- Audit (Terra xhigh, read-only): agent launches already scrub the switch (`goat2_engine_api::process::scrub_host_runtime_env`,
  per-crate `without_host_identity`), and so do forge/browser/engine/speech helpers before they spawn tools. But the host's
  own spawns inherit its environment: the login-shell probe (`crates/goat2-host/src/shell_environment.rs`), project scripts
  (`crates/goat2-host-core/src/projects/scripts.rs`), git (`crates/goat2-host-worktree/src/worktree/git.rs`), the screen
  helper and Pen. A standalone `goat2-host` started from an affected shell passed the switch to all of them.
- Observed now: the installed Antigravity could not run a live probe ("Individual quota reached", resets in about 128 h).

## Decisions
- Antigravity: the switch is no longer set; it stays in `REMOVED_ENVIRONMENT_KEYS`, so an inherited one is dropped.
- agent-device: the shims no longer export it; the launcher drops an inherited one before it starts the CLI.
- Host: `goat2-host` removes `ELECTRON_RUN_AS_NODE` from its own environment first thing in `main`, before any thread,
  so every inherited spawn path is clean at once. Helpers that need Node mode keep getting it on their own command.
- Explicit settings stay as given: a provider environment a person configured, or an agent's own ACP terminal request,
  can still set the variable on purpose.
- `apps/desktop/README.md`: the "unset it" note is replaced by the current behaviour.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_run_as_node_leaks` | run-as-node follow-up lane | Antigravity, agent-device, host start | see PR (2026-12-08) |

## Verification Proofs
- Red on f3855a3cda, green after (observed now, each on the real spawn path):
  - `cargo test -p goat2-engine-acp --test antigravity_shell_env`: a stand-in `agy` started by the real Antigravity
    launch opens `/bin/sh`; base: `present`, after: `absent` (with and without the switch on the host).
  - `cargo test -p goat2-host-device --lib shim_rejects_missing_flags`: the real shim and launcher on real `node`; the CLI
    and the shell it starts. Base: switch present; after: absent, also when the caller's shell has it.
  - `cargo test -p goat2-host --test electron_run_as_node`: `goat2-host serve` started with the switch; its login-shell
    probe in `SHELL`. Base: `present`, after: `absent`.
- Live (observed now, this branch's `goat2-host`, scratch data dir, started with `ELECTRON_RUN_AS_NODE=1`): a Codex thread's
  shell reported the switch absent, and the repo's Electron 45.5.0 binary answered `--version` with `v45.5.0` (in Node
  mode it answers `v24.22.3`).
- Full crate runs on this Mac (observed now, `RUST_TEST_THREADS=4`): `cargo fmt --check` and `cargo check --locked --all-targets` for
  goat2-engine-acp, goat2-host-device and goat2-host: exit 0. `cargo test -p goat2-host`: every target passes except
  `seam_contracts`, which needs Go (not installed on this Mac); the targets after it ran on the rebased head.
  `cargo test -p goat2-host-device`: 180 pass; the one failure,
  `physical_ios::tests::bridge_script_stream_disconnect_multi_viewer_and_rtcp_unittest`, passes when run alone (timing under load).
  `cargo test -p goat2-engine-acp`: `grok_sign_in::tests::timeout_kills_grandchild_process_group` hangs on this Mac on base too
  (pre-existing, unrelated). `antigravity_sign_in::tests::code_login_rejects_huge_no_newline_stdout_boundedly` failed beside it and
  passes 5/5 alone on base and branch (about 2.3 s against a 3 s deadline).
- `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0 on the rebased branch (rust-file-lines-over-1000 244/250);
  `node scripts/check-discipline.ts` 0 findings.
- Local review: Terra xhigh, APPROVE with no P0/P1. Both P2 notes were applied: the Antigravity cases run in child processes
  (no `set_var`), and the host test waits for the probe's marker before it waits for the server.
- NOT RUN: a live Antigravity turn (account quota exhausted on the test Mac); agent-device against a real simulator; Windows
  (`.cmd` shim change is a removed line only); Linux.

## Open Gaps
- None known in GOAT 2 for inherited copies. GOAT 1 findings from #4311 remain for the GOAT 1 maintainers.
