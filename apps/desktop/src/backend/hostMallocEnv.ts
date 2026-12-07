// macOS allocator settings for the goat2-host this app starts (the launchd service gets the same ones from its
// plist, crates/goat2-host-service/src/service/env.rs HOST_MALLOC_ENV; keep both lists equal). libmalloc reads
// them once when the host starts: space-efficient mode trades some allocator speed for a smaller resident set in a
// long-lived daemon, and with the nano zone off small allocations are packed by the scalable zone.
// GOAT2_HOST_MALLOC_ENV names the keys this app added, so the host removes exactly those before it starts agents,
// terminals or helpers; a value the person set themselves is kept and not named.

export const HOST_MALLOC_ENV: ReadonlyArray<readonly [name: string, value: string]> = [
  ["MallocSpaceEfficient", "1"],
  ["MallocNanoZone", "0"],
];
export const HOST_MALLOC_MARKER = "GOAT2_HOST_MALLOC_ENV";

/** Adds the allocator settings env lacks (macOS only) and records which ones it added. Applying twice changes nothing. */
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
