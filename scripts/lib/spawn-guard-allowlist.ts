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
  "crates/goat2-acp-mcp-bridge/src/lazy_stdio.rs": { maxMatches: 3, reason: "separate sidecar process (goat2-acp-mcp-bridge lazy-stdio): its only fd creations and spawns (reaper pipe, reaper, server) run on the proxy's single runtime thread, and the pipe is made close-on-exec before the next spawn, so no other thread can fork in between" },
  "crates/goat2-host-checkpoint/src/checkpoint/git.rs": { maxMatches: 2, reason: "one not migrated yet (goat2-host-checkpoint slice), the other a name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-projects/src/projects/clone/spawn.rs": { maxMatches: 2, reason: "name match only: posix_spawn and the fork fallback's pipe live in helpers that spawn_git_on_path calls only inside spawn_locked (R-FP-8a)" },
  "crates/goat2-host-worktree/src/worktree/git.rs": { maxMatches: 2, reason: "one not migrated yet (goat2-host-worktree slice), the other a name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-kit/src/shell_environment.rs": { maxMatches: 1, reason: "kept outside the lock: the login-shell probe spawns on a worker its caller abandons at a deadline, and a spawn stuck in exec would hold the process-wide lock for every guarded spawn; starts once in main before the runtime, but an abandoned worker can spawn later (residual; spawn_cloexec s23 review)" },
  "crates/goat2-host-cloud/src/drivers/codex/cli.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-forge/src/forge/fenced_starts.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-engine-api/src/vault_fence/launch.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-kit/src/fenced_start.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-mcp-dispatch/src/mcp/environment.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-projects/src/projects/scripts/fenced.rs": { maxMatches: 2, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-projects/src/projects/scripts/runner.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-scheduler/src/gate_script.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-terminal/src/bg_process_fenced.rs": { maxMatches: 1, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-host-worktree/src/worktree/setup_script/run.rs": { maxMatches: 2, reason: "name match only: FencedCommand::spawn takes the lock itself (goat2-engine-api vault_fence/command/start.rs)" },
  "crates/goat2-sandbox/src/broker/linux_net.rs": { maxMatches: 1, reason: "Linux only (cfg target_os), where std makes the pair close-on-exec in one call; the launcher process has one thread, and this layer 0 crate cannot use goat2_engine_api" },
};
