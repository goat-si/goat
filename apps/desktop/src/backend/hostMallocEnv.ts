// Keep these in sync with the launchd plist. libmalloc reads them at startup.
// Track only our additions so the host can remove them from children without losing user settings.

export const HOST_MALLOC_ENV: ReadonlyArray<readonly [name: string, value: string]> = [
  ["MallocSpaceEfficient", "1"],
  ["MallocNanoZone", "0"],
];
export const HOST_MALLOC_MARKER = "GOAT2_HOST_MALLOC_ENV";

export function applyHostMallocEnv(env: NodeJS.ProcessEnv, platform: NodeJS.Platform): void {
  if (platform !== "darwin" || env[HOST_MALLOC_MARKER] !== undefined) return;
  const added: string[] = [];
  for (const [name, value] of HOST_MALLOC_ENV) {
    if (env[name] !== undefined) continue;
    env[name] = value;
    added.push(name);
  }
  env[HOST_MALLOC_MARKER] = added.join(",");
}
