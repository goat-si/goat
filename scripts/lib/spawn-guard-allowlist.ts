/**
 * Production Rust files that still spawn a child or make a pipe or socketpair outside
 * goat2_engine_api::spawn_guard, each capped at its count when the ratchet started (lane
 * goat2_spawn_cloexec slice 1, 106 sites in 68 files). On macOS std, tokio and mio set close-on-exec
 * in a second call, so a child spawned meanwhile on another thread inherits the descriptor
 * (docs/lanes/goat2_spawn_cloexec.md). Caps only go down: a slice that moves a file's sites under the
 * lock lowers or removes its entry; any file not listed here has a cap of 0. A lane that moves one of
 * these files renames its key in the same commit.
 */
export const SPAWN_GUARD_ALLOWLIST: Readonly<Record<string, { readonly maxMatches: number; readonly reason: string }>> = {
  "crates/goat2-engine-sdk/src/pi/probe.rs": { maxMatches: 1, reason: "not migrated yet (goat2-engine-sdk slice)" },
  "crates/goat2-engine-sdk/src/process.rs": { maxMatches: 2, reason: "not migrated yet (goat2-engine-sdk slice)" },
  "crates/goat2-host-assets/src/assets/app_icons.rs": { maxMatches: 2, reason: "not migrated yet (goat2-host-assets slice)" },
  "crates/goat2-host-assets/src/files/ignore_rules.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-assets slice)" },
  "crates/goat2-host-assets/src/html_render/browser_capture.rs": { maxMatches: 4, reason: "not migrated yet (goat2-host-assets slice)" },
  "crates/goat2-host-checkpoint/src/checkpoint/git.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-checkpoint slice)" },
  "crates/goat2-host-cli/src/cli/service_cmd.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-cli slice)" },
  "crates/goat2-host-cli/src/cli/slot.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-cli slice)" },
  "crates/goat2-host-core/src/core/mod.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-core slice)" },
  "crates/goat2-host-core/src/cua/desktop_apps.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-core slice)" },
  "crates/goat2-host-core/src/mcp/environment.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-core slice)" },
  "crates/goat2-host-core/src/projects/scripts.rs": { maxMatches: 3, reason: "not migrated yet (goat2-host-core slice)" },
  "crates/goat2-host-core/src/sandbox.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-core slice)" },
  "crates/goat2-host-cua/src/cua/helper.rs": { maxMatches: 2, reason: "not migrated yet (goat2-host-cua slice)" },
  "crates/goat2-host-cua/src/cua/live_frames/helper_source.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-cua slice)" },
  "crates/goat2-host-cua/src/cua/permissions.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-cua slice)" },
  "crates/goat2-host-cua/src/cua/test_script.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-cua slice)" },
  "crates/goat2-host-device/src/device/test_exec.rs": { maxMatches: 2, reason: "test-only module (#[cfg(test)] mod test_exec in device/mod.rs; the per-file ratchet cannot see it)" },
  "crates/goat2-host-engines/src/providers/usage_ledger/pricing_catalog.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-engines slice)" },
  "crates/goat2-host-forge/src/forge/helper.rs": { maxMatches: 2, reason: "not migrated yet (goat2-host-forge slice)" },
  "crates/goat2-host-forge/src/forge/host.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-forge slice)" },
  "crates/goat2-host-projects/src/projects/clone.rs": { maxMatches: 4, reason: "not migrated yet (goat2-host-projects slice)" },
  "crates/goat2-host-projects/src/projects/named.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-projects slice)" },
  "crates/goat2-host-screen/src/screen/browser_helper.rs": { maxMatches: 2, reason: "not migrated yet (goat2-host-screen slice)" },
  "crates/goat2-host-screen/src/screen/child.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-screen slice)" },
  "crates/goat2-host-screen/src/screen/test_support.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-screen slice)" },
  "crates/goat2-host-service/src/host_process.rs": { maxMatches: 3, reason: "not migrated yet (goat2-host-service slice)" },
  "crates/goat2-host-service/src/service/auto_update.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-service slice; landed after the baseline, e35f2c94d99)" },
  "crates/goat2-host-service/src/service/fleet_updater.rs": { maxMatches: 2, reason: "not migrated yet (goat2-host-service slice)" },
  "crates/goat2-host-service/src/service/systemd.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-service slice)" },
  "crates/goat2-host-service/src/service/task.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-service slice)" },
  "crates/goat2-host-service/src/service/updater.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-service slice)" },
  "crates/goat2-host-service/src/ssh/host_prepare.rs": { maxMatches: 2, reason: "not migrated yet (goat2-host-service slice)" },
  "crates/goat2-host-worktree/src/worktree/directory.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-worktree slice)" },
  "crates/goat2-host-worktree/src/worktree/git.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-worktree slice)" },
  "crates/goat2-host-worktree/src/worktree/handles.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host-worktree slice)" },
  "crates/goat2-host-worktree/src/worktree/setup_script.rs": { maxMatches: 3, reason: "not migrated yet (goat2-host-worktree slice)" },
  "crates/goat2-host/src/pen_supervisor.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host slice)" },
  "crates/goat2-host/src/server.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host slice)" },
  "crates/goat2-host/src/shell_environment.rs": { maxMatches: 1, reason: "not migrated yet (goat2-host slice)" },
  "crates/goat2-mesh/src/pen/dial.rs": { maxMatches: 1, reason: "not migrated yet (goat2-mesh slice)" },
  "crates/goat2-parity/src/goat2_runner.rs": { maxMatches: 1, reason: "not migrated yet (goat2-parity slice)" },
  "crates/goat2-parity/src/mesh30/cpu.rs": { maxMatches: 3, reason: "not migrated yet (goat2-parity slice)" },
  "crates/goat2-parity/src/mesh30/real_runner.rs": { maxMatches: 1, reason: "not migrated yet (goat2-parity slice)" },
  "crates/goat2-parity/src/part1_demo.rs": { maxMatches: 5, reason: "not migrated yet (goat2-parity slice)" },
  "crates/goat2-parity/src/refs.rs": { maxMatches: 1, reason: "not migrated yet (goat2-parity slice)" },
  "crates/goat2-parity/src/target.rs": { maxMatches: 1, reason: "not migrated yet (goat2-parity slice)" },
};
