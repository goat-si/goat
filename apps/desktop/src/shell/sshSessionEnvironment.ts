// The SSH session variables an app opened over SSH drops at startup (main.ts), split from DesktopShellEnvironment.ts
// so the boot chunk does not carry the login-shell probe.

/**
 * Variables an SSH login sets. On macOS an app opened from an SSH session (`open -a`) runs in the
 * local GUI session but keeps them, and its children then act as if they ran over SSH: a provider
 * CLI moved its token storage and refused browser sign-in (corpus
 * macos-open-over-ssh-inherits-ssh-environment, goat-si/goat#3710). SSH_AUTH_SOCK stays: it may be
 * the local agent. Linux keeps all of them: an app started over SSH there may be shown remotely.
 * A provider adapter that sets one of them on purpose for its own child still does so.
 */
export const SSH_SESSION_ENV_NAMES = ["SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"] as const;

/** Removes the SSH session variables from env on macOS; returns the names it removed (never values). */
export function dropSshSessionEnvironment(env: NodeJS.ProcessEnv, platform: NodeJS.Platform): string[] {
  if (platform !== "darwin") return [];
  const removed: string[] = [];
  for (const name of SSH_SESSION_ENV_NAMES) {
    if (name in env) {
      delete env[name];
      removed.push(name);
    }
  }
  return removed;
}
