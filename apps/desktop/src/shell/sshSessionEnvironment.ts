// On macOS, open -a over SSH leaves remote markers in a local GUI session, breaking CLI sign-in.
// Keep SSH_AUTH_SOCK for the local agent. Linux can genuinely display the app remotely.
export const SSH_SESSION_ENV_NAMES = ["SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"] as const;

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
