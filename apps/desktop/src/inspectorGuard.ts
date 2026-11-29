// No inspector from other processes (owner 2026-11-30). The Dev build turns Electron's
// EnableNodeCliInspectArguments fuse off (scripts/build-dev-app.sh), so --inspect and SIGUSR1 no longer open
// one; with the fuse off, SIGUSR1's default action would end the app instead, so main ignores and logs it.
// A deliberate debugging build (GOAT2_DEV_INSPECT=1 at build time, recorded as "inspect": true in
// build-info.json) or GOAT2_DEV_INSPECT=1 at run time keeps Node's own SIGUSR1 inspector.

export interface InspectorBuild {
  readonly inspect?: boolean;
}

export function inspectorAllowed(env: NodeJS.ProcessEnv, build: InspectorBuild): boolean {
  return env.GOAT2_DEV_INSPECT === "1" || build.inspect === true;
}

/** Ignores SIGUSR1 (logging it) unless the inspector is allowed. Returns whether it installed the handler. */
export function installInspectorGuard(
  proc: Pick<NodeJS.Process, "on">,
  allowed: boolean,
  log: (line: string) => void,
): boolean {
  if (allowed) return false;
  proc.on("SIGUSR1", () => log("ignored SIGUSR1: GOAT 2 (Dev) takes no inspector"));
  return true;
}
