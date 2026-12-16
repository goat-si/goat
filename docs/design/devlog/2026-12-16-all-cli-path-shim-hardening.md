# CLI discovery and startup across providers

## Goal and baseline

The branch `goat2_all_cli_path_shim_hardening` starts at `413e24d5c4aa902357d3a742742f0ebc4dc72083`, including #6136 (`b343ff5ebbb`). A broken earlier launcher must not hide a working CLI. An explicit executable path remains pinned even on failure. No updater policy, Codex hooks, host-core or persisted settings change.

The fleet audit reported both Cursor aliases pointing at Grok, functioning Cursor installs with date-and-hash banners, dangling links, Pi reporting its version only on stderr, and Windows npm scripts competing with native executables. These are observations from the research lanes. The regression tests use local fixtures.

## Source audit at 413e24d5c4

Paths in the table are relative to `crates/`. The host registers Cursor, Muse, Pi, OpenCode and OmO together in `goat2-host-engines/src/engine/sdk.rs`. Provider installation discovery lives in the same crate. The ACP registry also supports arbitrary configured agents and arguments.

| Boundary | Source and behavior to check |
| --- | --- |
| Shared | `goat2-engine-api/src/path_env.rs:78` enumerates executable files. The two copies of `windows_shim.rs:112` in ACP and SDK could stop on an unusable first hit. `goat2-engine-api/src/windows_installs.rs:133` provides the no-PATH vendor fallback. |
| Host | `goat2-host-engines/src/providers/install_recipes.rs:377,671,709` and `install_recipes_windows.rs:387` discover copies and aliases before and after an install. `binary_identity.rs:28` accepted a name or a failed version probe as Cursor. |
| Codex | `goat2-engine-codex/src/program_fallback.rs:51` already protects session, probe, workspace skills, auth and one-shot discovery. `engine/fork.rs:48` starts a separate app-server. The fork request may create state even when no reply arrives. `state_volume.rs:676` owns volume diagnostics and Codex-specific redaction. |
| Claude | `goat2-engine-claude/src/probe.rs:127,552`, `probe/child.rs:89`, `auth/pty_unix.rs:86`, `auth/pty_windows.rs:46`, `engine/inner_process.rs:342,435` and `text_generation.rs:444` cover version, status, login, session and one-shot use. Session instructions can be in initialize. |
| ACP | `goat2-engine-acp/src/engine/factory_start.rs:291` starts the shared driver. `registry/mod.rs:289` includes OMP and MiniMax. `registry/catalog.rs:218` and `probe_registry.rs:1170` can pin the first discovery result prematurely. `probe_support.rs:212`, `probe_grok.rs:321` and `agents/grok_sign_in.rs:510` cover direct provider commands. Generic terminals and installer actions must never be replayed. |
| Cursor | `goat2-engine-cursor/src/args.rs:28`, `probe.rs:297`, `auth.rs:150,267,817` and `flavor.rs:54` feed separate status, model, auth and ACP paths. Each alias needs an identity decision before credentials are passed. |
| Pi and Muse | `goat2-engine-sdk/src/pi/probe.rs:198`, `pi/session/pump.rs:550`, `muse/probe.rs:50` and `muse/launch.rs:255` start short probes and long-lived RPC processes. Pi's session can carry instructions on launch. |
| OpenCode and OmO | `goat2-engine-opencode/src/select.rs:188`, `v1/probe.rs:314`, `v1/models_cache.rs:117`, `v2/probe.rs:264` and `runtime/server.rs:373` select a generation, query models and run the local server. Remote URL instances need no local binary. |

## Decisions

- Keep the invocation spelling and the effective child PATH. Compare canonical paths within a name only. Never rewrite links or settings. On Windows keep native precedence and only follow recognized npm shims to their target or Node plus its entry script. Ignore extensionless POSIX scripts. Preserve explicit paths and the vendor-specific discovery rules.
- Let the engine decide when it is safe to advance. Read-only probes and a startup transport closing before sensitive input are eligible. No retry after prompts, sensitive instructions, login actions or state-changing requests. Preserve authentication and protocol errors.
- Reject ambiguous Cursor identities on either alias. Treat presence before an install separately from launchability after it so repair does not confer ownership.
- The independent plan audit identified three risks. Cut off retries before sensitive initialization, preserve child PATHEXT and the npm leading script argument, and return only recognized diagnostic text without arbitrary suffixes. The amended plan passed the follow-up check.

## Regression evidence

Observed before the respective fixes on 2026-12-16

- The injected Windows lookup returned no launch for a POSIX shim and dead npm wrapper followed by a working npm pair. The shared resolver subsequently passed all nine injected Windows shim cases.
- The Codex stderr regression returned only the Node version. The host discovery regression selected a nonzero Cursor banner over a later working install. Both failed in the focused Cargo run.
- The isolated host discovery fixture selected the broken Pi wrapper over a later working copy. The post-change check runs both Cursor aliases and Pi, including stderr-only output.

## Implementation and review

The implementation landed locally in `a046293ae46262c787ebd935bdfe950d75ceafe3`. Follow-up `1caf1acbf1496caf92a078cb101d95c62a51019d` records the verified binary in the Cursor probe and keeps Grok diagnostics on the invocation path. OmO uses the SDK Pi profile. OMP is the local ACP preset. There is no separate host-providers crate in this tree.

The implementation review found three P1 issues. A bare miss could re-enter an unsafe relative search, a Cursor version refusal could fall through, and successive OpenCode launches could receive the same credentials. The fix omits unsafe PATH entries from automatic selection, treats Cursor auth refusal as terminal and isolates OpenCode version checks when there are multiple candidates. Each owned server attempt gets a new generated password. A configured password, credential-bearing environment, config override or argument value pins the launch after a process has run. No change to update ownership or retry policy.

The Codex fork regression failed with a closed connection during initialize before the change. The new test verifies the working child sees exactly one fork request. The bare-miss regression failed with the original program name returned for a relative-only PATH. The shared resolver now returns no candidate in that POSIX case.

## Verification

The first combined run encountered an existing Grok sign-in FIFO timeout hang, a Pi fake child missing its 500 ms deadline and missing or superseded Rust artifacts in the documentation-test phase during competing builds. The two library suites passed serially (759 ACP and 165 SDK). The final verification uses one Cargo job at a time. No assertions, ratchet ceilings or ignore attributes were relaxed.

Observed on code commit `1caf1acbf1496caf92a078cb101d95c62a51019d`, macOS, 2026-12-16. The package list for both Cargo commands is `-p goat2-engine-api -p goat2-engine-acp -p goat2-engine-claude -p goat2-engine-codex -p goat2-engine-cursor -p goat2-engine-opencode -p goat2-engine-sdk -p goat2-host-engines`.

- `scripts/disk-preflight.sh` passed before builds. The debug dependency directory contained zero dSYM bundles.
- `cargo test --locked --no-fail-fast <packages> -- --test-threads=1` exited 0. Across 130 top-level target summaries, including the eight doc-test invocations, 3,179 passed, 0 failed and 9 were ignored. The count excludes nested filtered child summaries. Both earlier timeout cases passed in this run.
- `cargo clippy --locked <packages> --all-targets -- -D warnings` exited 0.
- `cargo fmt --all --check`, `pnpm check:ratchets` and `git diff --check` exited 0. `node scripts/check-discipline.ts 413e24d5c4 HEAD` reported zero findings. The checker in this tree is TypeScript.
- NOT RUN: execution on native Windows or Linux. The Windows lookup and launcher tests use injected files on macOS.
- NOT RUN: the nine ignored real-provider checks for Claude, Codex and OpenCode. No live sign-in, paid turn or package repair was attempted.

Rollback is a revert of the change. It requires no settings or data migration.
