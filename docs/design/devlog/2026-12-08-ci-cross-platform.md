# CI-CROSS-PLATFORM: Windows and macOS gates in ci.yml

## Goal
Catch `#[cfg(windows)]` and `#[cfg(target_os = "macos")]` compile, lint and test regressions before a release build
does. Base: `origin/goat2` `62d0c3e69f99`. Branch `goat2_ci_cross_platform`. Hold until after the 20261208.1 cut and
#4476 (then #4480 and the Windows Clippy cleanup lane land first).

## Decisions
- PR and push runs: new **Fast Windows Rust check** (`fast-windows`) on hosted `ubuntu-latest`, never lidge. Same
  crate selection as Fast Rust check (`scripts/ci-select-rust-crates.py`, fail-open `--workspace`), pinned cargo-xwin
  v0.24.2 (same asset and SHA-256 as `goat2-release.yml`) through `.github/actions/setup-cargo-xwin`, cached
  `XWIN_CACHE_DIR` (about 1.1 GB on disk, one key), rust-cache `shared-key: fast-check-windows` written only on goat2.
  It runs `cargo xwin check --target x86_64-pc-windows-msvc --locked --all-targets`. PR Fast Gate waits on it.
- Full suite (`workflow_dispatch` lane=full or lane=rust; lane=windows / lane=macos run one platform):
  - **Windows cross-lint**: lidge when `LIDGE_RUNNERS` is on and the run is trusted, else `ubuntu-latest`;
    `cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets --locked -- -D warnings`.
  - **Windows unit tests**: `windows-2025`, `cargo test --locked --no-fail-fast --lib` for `WINDOWS_TEST_CRATES`.
  - **macOS lint & tests**: `[self-hosted, macOS, ARM64, goat, mac-studio]` only when the new repository variable
    `MAC_STUDIO_RUNNERS` is `on` and the run is not a fork pull request, else `macos-15`; workspace Clippy
    `-D warnings` plus `cargo test --lib` for `MACOS_TEST_CRATES`.
  - **Cross-platform** (hosted) requires all three; it is a new `REQUIRED_CI_JOBS` entry (owner chose strict and
    required, 2026-12-08), mirrored in `goat2-release.yml` prepare, `docs/RELEASE.md`, `MAINTAINERS.md`,
    `AGENTS.md`, `CONTRIBUTING.md`. `scripts/ci-full.sh` lanes now match ci.yml (`windows`, `macos` added; the
    removed `render`, `login`, `mesh` lanes dropped).
- `goat2-parity` is not excluded: the whole workspace compiles for Windows with all targets (below).
- `scripts/goat2-release.test.ts` now also asserts that PR Fast Gate and every job it waits on run on
  `ubuntu-latest` (red when `fast-windows` was moved to lidge in a probe edit).

## Windows evidence (local cargo-xwin 0.24.2, private scratch toolchain, `62d0c3e69f99`)
- `cargo xwin check --target x86_64-pc-windows-msvc --locked --all-targets --workspace`: exit 0 (warnings only).
- `cargo xwin clippy ... --workspace --all-targets --locked -- -D warnings`: exit 101. Without `-D warnings` and with
  `-A clippy::never_loop` it reaches every crate: 188 distinct warnings in 23 crates plus one deny-by-default error.
  #4476 clears the engine crates' share; the rest is the FIX-WIN-WORKSPACE-CLIPPY lane. Windows cross-lint stays red
  until both land.

| crate | warnings |
|---|---|
| goat2-host-assets | 29 |
| goat2-engine-acp | 28 |
| goat2-host-forge | 21 |
| goat2-host-core | 20 |
| goat2-host-projects | 20 |
| goat2-host | 19 |
| goat2-host-worktree | 9 |
| goat2-host-engines | 8 |
| goat2-phone | 6 |
| goat2-host-device | 5 |
| goat2-engine-claude | 3 |
| goat2-engine-sdk | 3 |
| goat2-host-secrets | 3 |
| goat2-host-diagnostics | 2 |
| goat2-host-mcp | 2 |
| goat2-host-ws | 2 |
| goat2-screen-cell | 2 |
| goat2-engine-codex | 1 |
| goat2-host-cli | 1 |
| goat2-host-cua | 1 |
| goat2-host-mesh | 1 |
| goat2-host-service | 1 |
| goat2-host-store | 1 |
| **total** | **188** in 23 crates, plus the never_loop error |

<details><summary>Full inventory (file:line:col: message)</summary>

```text
crates/goat2-host-assets/src/html_render/browser_install.rs:535:5: error: this loop never actually loops (clippy::never_loop, deny by default)
crates/goat2-engine-acp/src/agents/antigravity_account.rs:488:19: warning: method `watch_check_starts` is never used
crates/goat2-engine-acp/src/agents/antigravity_media.rs:384:9: warning: unused import: `serde_json::json`
crates/goat2-engine-acp/src/agents/antigravity_media.rs:385:9: warning: unused import: `std::path::PathBuf`
crates/goat2-engine-acp/src/agents/antigravity_media.rs:388:11: warning: constant `PNG` is never used
crates/goat2-engine-acp/src/agents/antigravity_transcript.rs:598:11: warning: constant `CHILD` is never used
crates/goat2-engine-acp/src/agents/antigravity_user_files.rs:282:8: warning: function `gemini` is never used
crates/goat2-engine-acp/src/agents/antigravity_user_files.rs:311:11: warning: constant `LINKED` is never used
crates/goat2-engine-acp/src/agents/antigravity_user_files.rs:320:8: warning: function `entries` is never used
crates/goat2-engine-acp/src/probe_registry.rs:588:13: warning: variable does not need to be mutable
crates/goat2-engine-acp/src/probe_support.rs:320:5: warning: variant `Enotdir` is never constructed
crates/goat2-engine-acp/src/process.rs:457:5: warning: field `pid` is never read
crates/goat2-engine-acp/src/process.rs:508:5: warning: field `exit_observed` is never read
crates/goat2-engine-acp/src/process.rs:934:13: warning: variable does not need to be mutable
crates/goat2-engine-acp/src/registry/catalog.rs:278:19: warning: method `reserve_for_test` is never used
crates/goat2-engine-acp/src/registry/install.rs:1090:9: warning: unused variable: `make_executable`: help: if this is intentional, prefix it with an underscore: `_make_executable`
crates/goat2-engine-acp/src/registry/install.rs:384:20: warning: unnecessary closure used to substitute value for `Option::None`
crates/goat2-engine-acp/src/text_generation.rs:51:13: warning: variable does not need to be mutable
crates/goat2-engine-acp/tests/acp_auth.rs:16:5: warning: unused import: `std::path::Path`
crates/goat2-engine-acp/tests/acp_auth.rs:22:65: warning: unused imports: `ProviderAuthTerminalSize`, `ServerProviderAuthStatus`, and `ServerProviderState`
crates/goat2-engine-acp/tests/acp_auth.rs:26:5: warning: unused imports: `AntigravityInstallation`, `AntigravityLaunch`, and `Antigravity`
crates/goat2-engine-acp/tests/acp_auth.rs:29:5: warning: unused imports: `AntigravityAuthConfig`, `AntigravityAuthMethod`, and `AntigravityProfile`
crates/goat2-engine-acp/tests/acp_auth.rs:34:5: warning: unused import: `goat2_engine_acp::flavor::ObservedAccount`
crates/goat2-engine-acp/tests/acp_auth.rs:35:5: warning: unused import: `goat2_engine_acp::registry::RegistryAgentFlavor`
crates/goat2-engine-acp/tests/acp_auth.rs:36:33: warning: unused imports: `SignInFlows` and `self`
crates/goat2-engine-acp/tests/acp_auth.rs:37:42: warning: unused import: `LaunchCommand`
crates/goat2-engine-acp/tests/acp_auth.rs:39:5: warning: unused import: `EngineError`
crates/goat2-engine-acp/tests/registry_agents.rs:15:73: warning: unused import: `RequestAnswer`
crates/goat2-engine-acp/tests/registry_agents.rs:9:55: warning: unused imports: `RequestKind` and `RequestOutcome`
crates/goat2-engine-claude/src/engine.rs:3736:9: warning: unused import: `crate::protocol::ContextUsageDetail`
crates/goat2-engine-claude/src/process.rs:272:5: warning: field `detached_marker` is never read
crates/goat2-engine-claude/src/text_generation.rs:46:13: warning: variable does not need to be mutable
crates/goat2-engine-codex/tests/probe.rs:1236:9: warning: variable does not need to be mutable
crates/goat2-engine-sdk/src/pi/text_generation.rs:38:13: warning: variable does not need to be mutable
crates/goat2-engine-sdk/tests/host_identity.rs:11:24: warning: unused imports: `PiFactory` and `PiProfile`
crates/goat2-engine-sdk/tests/host_identity.rs:9:5: warning: unused import: `goat2_engine_api::EngineFactory`
crates/goat2-host-assets/src/assets/mod.rs:526:9: warning: variable does not need to be mutable
crates/goat2-host-assets/src/files/file_io.rs:144:5: warning: fields `data` and `worktrees` are never read
crates/goat2-host-assets/src/files/file_io.rs:1957:9: warning: variant `After` is never constructed
crates/goat2-host-assets/src/files/file_io.rs:1963:12: warning: function `set` is never used
crates/goat2-host-assets/src/files/list.rs:644:9: warning: variants `Open` and `Recheck` are never constructed
crates/goat2-host-assets/src/files/list.rs:651:12: warning: function `set` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:1049:4: warning: function `required_str` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:1058:6: warning: enum `RequestAction` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:1064:4: warning: function `request_action` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:1088:4: warning: function `clip_text` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:1101:4: warning: function `console_message` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:12:45: warning: unused import: `time::Duration`
crates/goat2-host-assets/src/html_render/browser_capture.rs:18:38: warning: unused import: `AsyncReadExt`
crates/goat2-host-assets/src/html_render/browser_capture.rs:18:38: warning: unused imports: `AsyncReadExt` and `time::timeout`
crates/goat2-host-assets/src/html_render/browser_capture.rs:24:7: warning: constant `PAGE_ORIGIN` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:25:7: warning: constant `PAGE_URL` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:26:7: warning: constant `SETTLE` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:27:7: warning: constant `MEASURE` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:28:7: warning: constant `MAX_CONSOLE_MESSAGES` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:29:7: warning: constant `MAX_CONSOLE_TEXT_UNITS` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:30:7: warning: constant `MAX_CAPTURE_HEIGHT` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:45:4: warning: function `diagnose_stderr` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:726:7: warning: constant `MAX_CDP_MESSAGE` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:727:6: warning: type alias `Reader` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:728:6: warning: type alias `Writer` is never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:730:8: warning: struct `Cdp` is never constructed
crates/goat2-host-assets/src/html_render/browser_capture.rs:767:8: warning: associated items `new`, `reset`, `post`, `command`, `receive`, and `capture_in_context` are never used
crates/goat2-host-assets/src/html_render/browser_capture.rs:786:8: warning: method `reset` is never used
crates/goat2-host-assets/src/html_render/browser_install.rs:296:9: warning: variable does not need to be mutable
crates/goat2-host-cli/src/cli/slot.rs:298:15: warning: function `is_pid_alive` is never used
crates/goat2-host-core/src/bot/waits.rs:1138:4: warning: function `fingerprint` is never used
crates/goat2-host-core/src/code_join_tests.rs:13:18: warning: unused import: `Value`
crates/goat2-host-core/src/core/mod.rs:3390:19: warning: method `abort_tracked_since` is never used
crates/goat2-host-core/src/core/tool_images.rs:467:13: warning: variable does not need to be mutable
crates/goat2-host-core/src/core/tool_images.rs:467:37: warning: useless use of `vec!`
crates/goat2-host-core/src/cua/desk.rs:280:19: warning: method `open_test_audit_log` is never used
crates/goat2-host-core/src/mcp/artifact_transfer.rs:19:5: warning: unused import: `std::ffi::OsStr`
crates/goat2-host-core/src/mcp/extra_dispatch/html_preview.rs:196:9: warning: variable does not need to be mutable
crates/goat2-host-core/src/mcp/remote_dispatch_security_tests.rs:545:9: warning: variable does not need to be mutable
crates/goat2-host-core/src/projects/host_tests.rs:8:16: warning: unused imports: `ProjectScript`, `ThreadEnvModeKnown`, and `ThreadEnvMode`
crates/goat2-host-core/src/projects/scripts.rs:1503:5: warning: variants `Completed` and `TimedOut` are never constructed
crates/goat2-host-core/src/projects/scripts.rs:26:27: warning: unused import: `Instant`
crates/goat2-host-core/src/projects/scripts.rs:428:25: warning: unused variable: `pgid`: help: if this is intentional, prefix it with an underscore: `_pgid`
crates/goat2-host-core/src/projects/scripts.rs:576:14: warning: unused variable: `child_arc`: help: if this is intentional, prefix it with an underscore: `_child_arc`
crates/goat2-host-core/src/projects/scripts.rs:576:25: warning: unused variable: `reaped`: help: if this is intentional, prefix it with an underscore: `_reaped`
crates/goat2-host-core/src/projects/scripts.rs:576:33: warning: unused variable: `stopped`: help: if this is intentional, prefix it with an underscore: `_stopped`
crates/goat2-host-core/src/projects/scripts.rs:576:50: warning: unused variable: `pgid`: help: if this is intentional, prefix it with an underscore: `_pgid`
crates/goat2-host-core/src/sandbox.rs:196:13: warning: variable does not need to be mutable
crates/goat2-host-core/src/worktree/remove_host.rs:35:12: warning: function `install` is never used
crates/goat2-host-core/src/worktree/restore.rs:805:13: warning: variable does not need to be mutable
crates/goat2-host-cua/src/cua/driver.rs:42:16: warning: glob import doesn't reexport anything with visibility `pub(crate)` because no imported item is public enough
crates/goat2-host-device/src/device/test_exec.rs:25:21: warning: function `spawn_when_runnable` is never used
crates/goat2-host-device/src/physical_ios/native_backend.rs:76:5: warning: variant `Fixed` is never constructed
crates/goat2-host-device/src/physical_ios/native_backend_uds.rs:451:25: warning: method `mark_auth_unknown_for_test` is never used
crates/goat2-host-device/src/physical_ios/native_daemon.rs:359:13: warning: variable does not need to be mutable
crates/goat2-host-device/src/physical_ios/sidecar.rs:233:13: warning: variable does not need to be mutable
crates/goat2-host-diagnostics/src/strays.rs:996:17: warning: variable does not need to be mutable
crates/goat2-host-diagnostics/src/tests.rs:3:23: warning: unused import: `PathBuf`
crates/goat2-host-engines/src/providers/install_recipes.rs:393:17: warning: variable does not need to be mutable
crates/goat2-host-engines/src/providers/install_recipes_tests.rs:110:8: warning: static `SH_RECIPE` is never used
crates/goat2-host-engines/src/providers/install_recipes_tests.rs:121:10: warning: function `next_phase` is never used
crates/goat2-host-engines/src/providers/install_recipes_tests.rs:130:4: warning: function `run` is never used
crates/goat2-host-engines/src/providers/install_recipes_tests.rs:309:8: warning: static `NPM_RECIPE` is never used
crates/goat2-host-engines/src/providers/install_recipes_tests.rs:321:4: warning: function `run_recipe` is never used
crates/goat2-host-engines/src/providers/install_recipes_tests.rs:345:10: warning: function `end` is never used
crates/goat2-host-engines/src/providers/mod.rs:3870:13: warning: variable does not need to be mutable
crates/goat2-host-forge/src/forge/azure_credentials_tests.rs:105:8: warning: methods `login` and `calls` are never used
crates/goat2-host-forge/src/forge/azure_credentials_tests.rs:144:4: warning: function `account` is never used
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:140:8: warning: struct `Fixture` is never constructed
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:146:4: warning: function `fixture` is never used
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:16:7: warning: constant `JWT` is never used
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:17:7: warning: constant `FAKE_AZ` is never used
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:193:8: warning: methods `login`, `az_calls`, and `list_input` are never used
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:29:8: warning: struct `Probe` is never constructed
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:55:6: warning: type alias `Seen` is never used
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:58:8: warning: struct `Backend` is never constructed
crates/goat2-host-forge/src/forge/azure_wiring_tests.rs:62:8: warning: method `record` is never used
crates/goat2-host-forge/src/forge/cli_credentials_tests.rs:42:8: warning: struct `Fake` is never constructed
crates/goat2-host-forge/src/forge/cli_credentials_tests.rs:47:8: warning: associated items `new`, `bin`, `login`, `calls`, `env`, and `credentials` are never used
crates/goat2-host-forge/src/forge/cli_credentials_tests.rs:5:7: warning: constant `FAKE_GH` is never used
crates/goat2-host-forge/src/forge/cli_credentials_tests.rs:94:4: warning: function `account` is never used
crates/goat2-host-forge/src/forge/git_actions/progress_tests.rs:11:8: warning: struct `NoPr` is never constructed
crates/goat2-host-forge/src/forge/git_actions/progress_tests.rs:1:17: warning: unused imports: `Arc` and `Mutex`
crates/goat2-host-forge/src/forge/git_actions/progress_tests.rs:4:5: warning: unused imports: `GitActionProgressEvent`, `GitActionProgressPhase`, `GitActionProgressStream`, and `GitStackedAction`
crates/goat2-host-forge/src/forge/git_actions/progress_tests.rs:7:23: warning: unused imports: `ACTIVE_GIT_ACTION_PROGRESS` and `GitActionProgressSink`
crates/goat2-host-forge/src/forge/git_actions/progress_tests.rs:8:29: warning: unused imports: `repo` and `run`
crates/goat2-host-forge/src/forge/host.rs:1209:19: warning: method `repo_lock_for_tests` is never used
crates/goat2-host-mcp/src/mcp/mod.rs:1005:4: warning: function `router_with_service` is never used
crates/goat2-host-mcp/src/mcp/operations.rs:309:19: warning: method `expire_records_for_test` is never used
crates/goat2-host-mesh/src/remote_update.rs:1515:9: warning: large size difference between variants: the entire enum is at least 248 bytes
crates/goat2-host-projects/src/lib.rs:13:16: warning: unused import: `goat2_host_assets::files`
crates/goat2-host-projects/src/projects/clone.rs:690:7: warning: constant `GROUP_EXIT_WARN` is never used
crates/goat2-host-projects/src/projects/clone_cleanup.rs:219:33: warning: variable does not need to be mutable
crates/goat2-host-projects/src/projects/clone_cleanup.rs:21:5: warning: unused import: `goat2_contracts::ProjectCloneFailureReason as Reason`
crates/goat2-host-projects/src/projects/clone_cleanup.rs:23:32: warning: unused import: `FolderId`
crates/goat2-host-projects/src/projects/clone_fallback.rs:550:17: warning: call to `set_readonly` with argument `false`
crates/goat2-host-projects/src/projects/clone_policy.rs:218:4: warning: function `strip_prefix_policy` is never used
crates/goat2-host-projects/src/projects/clone_policy.rs:28:20: warning: unused import: `CloneEffect`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:11:20: warning: unused imports: `CloneEffect`, `CloneOptions`, and `self`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:14:5: warning: unused import: `check_hard_denylist`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:16:31: warning: unused import: `hook`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:17:28: warning: unused imports: `ProjectCloneTracker` and `StartProjectCloneRequest`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:18:13: warning: unused imports: `ProjectsOptions` and `Projects`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:36:4: warning: function `clone_input` is never used
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:4:5: warning: unused import: `std::sync::Arc`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:5:5: warning: unused import: `std::time::Duration`
crates/goat2-host-projects/src/projects/clone_policy_tests.rs:8:61: warning: unused imports: `ProjectClonePhase as Phase` and `ProjectText`
crates/goat2-host-projects/src/projects/clone_race_tests.rs:2:32: warning: unused import: `clone`
crates/goat2-host-projects/src/projects/clone_race_tests.rs:67:4: warning: function `input` is never used
crates/goat2-host-projects/src/projects/clone_race_tests.rs:6:5: warning: unused import: `ProjectCloneFailureReason as Reason`
crates/goat2-host-secrets/src/passkeys.rs:24:43: warning: unused imports: `BlockedHostCategory` and `NEEDS_HUMAN_STATUS`
crates/goat2-host-secrets/src/passkeys.rs:27:5: warning: unused import: `super::redact`
crates/goat2-host-secrets/src/passkeys.rs:96:7: warning: constant `MAX_BRIDGE_DETAIL_CHARS` is never used
crates/goat2-host-service/src/update.rs:1172:15: warning: function `curl_args_for_url` is never used
crates/goat2-host-store/src/artifacts/blobs.rs:120:9: warning: variable does not need to be mutable
crates/goat2-host-worktree/src/worktree/include.rs:399:5: warning: unused variable: `worktree`: help: if this is intentional, prefix it with an underscore: `_worktree`
crates/goat2-host-worktree/src/worktree/removal.rs:335:13: warning: variable does not need to be mutable
crates/goat2-host-worktree/src/worktree/setup_script.rs:16:27: warning: unused import: `Instant`
crates/goat2-host-worktree/src/worktree/setup_script.rs:1927:7: warning: constant `PARTIAL_LINE_MAX` is never used
crates/goat2-host-worktree/src/worktree/setup_script.rs:1930:7: warning: constant `EXIT_DRAIN` is never used
crates/goat2-host-worktree/src/worktree/setup_script.rs:20:5: warning: unused import: `tokio::io::AsyncReadExt`
crates/goat2-host-worktree/src/worktree/setup_script.rs:22:18: warning: unused imports: `GroupGuard` and `LineSplitter`
crates/goat2-host-worktree/src/worktree/setup_script.rs:23:5: warning: unused import: `tokio::process::Command`
crates/goat2-host-worktree/src/worktree/snapshot.rs:143:13: warning: variable does not need to be mutable
crates/goat2-host-ws/src/lib.rs:89:20: warning: unused import: `goat2_host_worktree::*`
crates/goat2-host-ws/src/ws/tests.rs:4117:10: warning: function `open_and_watch` is never used
crates/goat2-host/src/pen_service.rs:1236:10: warning: type alias `WatchScript` is never used
crates/goat2-host/src/pen_service.rs:1310:8: warning: function `snapshot_line` is never used
crates/goat2-host/src/pen_supervisor.rs:475:5: warning: field `graceful_stop_timeout` is never read
crates/goat2-host/src/server.rs:38:40: warning: unused imports: `local_request` and `private_staging_dir`
crates/goat2-host/tests/artifacts_mcp.rs:298:9: warning: variable does not need to be mutable
crates/goat2-host/tests/forge_helper.rs:40:4: warning: function `v1_hooks` is never used
crates/goat2-host/tests/forge_wiring.rs:28:66: warning: unused import: `GhCliPrDriver`
crates/goat2-host/tests/forge_wiring.rs:3275:9: warning: variable does not need to be mutable
crates/goat2-host/tests/projects_lifecycle.rs:11:23: warning: unused import: `PathBuf`
crates/goat2-host/tests/projects_lifecycle.rs:121:4: warning: function `wt_workspace` is never used
crates/goat2-host/tests/projects_lifecycle.rs:147:10: warning: function `poll_file` is never used
crates/goat2-host/tests/projects_lifecycle.rs:162:10: warning: function `poll_observed_check` is never used
crates/goat2-host/tests/projects_lifecycle.rs:17:19: warning: unused imports: `LogEvent`, `ParentRef`, `SettledOverride`, and `ThreadChanged`
crates/goat2-host/tests/projects_lifecycle.rs:182:10: warning: function `wait_for_run_finished` is never used
crates/goat2-host/tests/projects_lifecycle.rs:26:5: warning: unused imports: `ObservedCheckSkipReason`, `ObservedCheckStatus`, `ProjectCreate`, `ProjectsOptions`, and `Projects`
crates/goat2-host/tests/projects_lifecycle.rs:30:37: warning: unused import: `ThreadStore`
crates/goat2-host/tests/projects_lifecycle.rs:98:4: warning: function `mk_script` is never used
crates/goat2-host/tests/remote_panels.rs:29:28: warning: unused import: `TerminalConfig`
crates/goat2-host/tests/thread_actions.rs:4028:4: warning: function `chrono_future_ms` is never used
crates/goat2-phone/src/sidecar.rs:37:16: warning: unused import: `uds::make_uid_scoped_socket_dir_in`
crates/goat2-phone/src/sidecar_tests.rs:19:5: warning: unused imports: `ActionEffect`, `CommandReceipt`, `DeviceDescriptor`, `LiveInputEvent`, `Orientation`, `PhoneError`, and `Platform`
crates/goat2-phone/src/sidecar_tests.rs:564:8: warning: struct `FakeObserve` is never constructed
crates/goat2-phone/src/sidecar_tests.rs:576:6: warning: enum `MalformedElements` is never used
crates/goat2-phone/src/sidecar_tests.rs:585:7: warning: constant `CLEAN_OBSERVE` is never used
crates/goat2-phone/src/sidecar_tests.rs:690:7: warning: constant `FAKE_PNG` is never used
crates/goat2-screen-cell/src/protocol.rs:576:14: warning: unused variable: `tx`: help: if this is intentional, prefix it with an underscore: `_tx`
crates/goat2-screen-cell/tests/hardening.rs:9:25: warning: unused import: `CpuTimestamp`
```
</details>

## Windows unit tests
Native probe on the Windows PC (Windows 11, Rust 1.95.0, plain cargo without kache, scrubbed env) at `62d0c3e69f99`,
`cargo test --locked --lib --no-fail-fast`, two runs with identical per-test results (passed/failed):
goat2-engine-acp 452/4, goat2-engine-api 78/1 (both Unix-path fixtures; #4476 fixes them and reports ACP 456, API 78,
Claude 72, Codex 70 passing on Windows), goat2-engine-claude 72/0, goat2-engine-codex 70/0, goat2-engine-sdk 61/29.
So `WINDOWS_TEST_CRATES` is the four engine crates and is green once #4476 lands. Left out until fixed (workspace run,
interrupted after about 36 minutes): goat2-engine-sdk (Unix programs such as `/bin/cat`), goat2-host-core 7 failures,
goat2-host-engines 8, goat2-host-assets 8, goat2-host-speech 4, goat2-host-device 3, goat2-host-worktree 1,
goat2-host-cli 1, goat2-host-ws (two tests hang, `crates/goat2-host-ws/src/ws/tests.rs` near lines 5345 and 5430),
goat2-host-forge (passes, but its deadline test waits about 600 s on a `ping -n 600` fixture).

## macOS
Not run on a Mac in this lane: the reachable Macs run an older GOAT that refuses restricted remote sessions. The
test list was picked by reading the code: `goat2-host-cua` tests use fake drivers, and its one live TCC test
(`the_host_reads_its_own_responsible_process_on_macos`) is written for runs outside GOAT (Terminal, SSH, CI); launchd
and service code in `goat2-host-service` runs through a fake command runner. `goat2-host-device` is left out (one test
needs an iOS Simulator host on macOS).

## Verification
- actionlint 1.7.11 (with shellcheck 0.10.0) on all workflows and the new composite action: exit 0.
- `node --test scripts/goat2-release.test.ts`: 15/15 pass; the new runner assertion fails when `fast-windows` is
  moved to lidge.
- `node scripts/check-ratchets.ts`: pass. `node scripts/check-discipline.ts origin/goat2`: 0 findings.
- Independent review (Codex gpt-6.1-terra, xhigh): no P0/P1.
- NOT RUN: any GitHub Actions run of the new jobs (this machine's token cannot dispatch workflows); the coordinator
  dispatches `ci.yml` lane=windows and lane=macos on the branch. macOS Clippy and tests on any Mac. Windows unit tests
  with #4476 merged (taken from #4476's own Windows run).
