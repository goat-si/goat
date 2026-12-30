// With the inspector fuse off, SIGUSR1 would terminate the app. Only a build with the fuse
// enabled can opt into Node's inspector, regardless of runtime environment settings.

export interface InspectorBuild {
  readonly inspect?: boolean;
}

export function inspectorAllowed(env: NodeJS.ProcessEnv, build: InspectorBuild, packaged: boolean): boolean {
  return packaged ? build.inspect === true : env.GOAT2_DEV_INSPECT === "1";
}

export function publishInspectorDecision(env: NodeJS.ProcessEnv, allowed: boolean): void {
  if (allowed) env.GOAT2_DEV_INSPECT = "1";
  else delete env.GOAT2_DEV_INSPECT;
}

// Node parses inspector flags before our guard runs. Quotes, escapes and underscores can hide
// a flag, so drop the whole variable on a possible match instead of rewriting Node's syntax.
const MENTIONS_INSPECTOR = /inspect|debug[-_]port/i;
const QUOTING = /["'\\]/g;

export function mentionsInspector(nodeOptions: string): boolean {
  return MENTIONS_INSPECTOR.test(nodeOptions.replace(QUOTING, ""));
}

export function stripInspectOptions(env: NodeJS.ProcessEnv, allowed: boolean): boolean {
  if (allowed || env.NODE_OPTIONS === undefined || !mentionsInspector(env.NODE_OPTIONS)) return false;
  delete env.NODE_OPTIONS;
  return true;
}

// Stock Node helpers still honor NODE_OPTIONS even when Electron's fuse is off.
// In packaged non-debug builds, preload hooks could run before our guards.
export type NodeOptionsScrub = "inspector" | "all" | null;

export function scrubNodeOptions(env: NodeJS.ProcessEnv, allowed: boolean, packaged: boolean): NodeOptionsScrub {
  if (packaged && !allowed) {
    if (env.NODE_OPTIONS === undefined) return null;
    delete env.NODE_OPTIONS;
    return "all";
  }
  return stripInspectOptions(env, allowed) ? "inspector" : null;
}

export function installInspectorGuard(
  proc: Pick<NodeJS.Process, "on">,
  allowed: boolean,
  log: (line: string) => void,
): boolean {
  if (allowed) return false;
  proc.on("SIGUSR1", () => log("ignored SIGUSR1: GOAT 2 (Dev) takes no inspector"));
  return true;
}
