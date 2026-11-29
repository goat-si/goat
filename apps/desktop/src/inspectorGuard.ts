// No inspector from other processes (owner 2026-11-30). The Dev build turns Electron's
// EnableNodeCliInspectArguments fuse off (scripts/build-dev-app.sh), so --inspect and SIGUSR1 no longer open
// one; with the fuse off, SIGUSR1's default action would end the app instead, so main ignores and logs it.
// Only a deliberate debugging build (GOAT2_DEV_INSPECT=1 at build time: fuse kept on, recorded as
// "inspect": true in build-info.json) keeps Node's own SIGUSR1 inspector. A packaged build with the fuse off
// ignores GOAT2_DEV_INSPECT at run time: the fuse would refuse the inspector anyway, and without the guard
// SIGUSR1 could end the app. An unpackaged run (stock Electron, fuse on) follows GOAT2_DEV_INSPECT=1.
// Main publishes the decision as GOAT2_DEV_INSPECT in its own environment, so the host and the engine
// helpers it starts (apps/engine-helper/src/inspectorGuard.ts) decide the same way.

export interface InspectorBuild {
  readonly inspect?: boolean;
}

export function inspectorAllowed(env: NodeJS.ProcessEnv, build: InspectorBuild, packaged: boolean): boolean {
  return packaged ? build.inspect === true : env.GOAT2_DEV_INSPECT === "1";
}

/** Sets GOAT2_DEV_INSPECT to the decision ("1" or unset), for the processes this one starts. */
export function publishInspectorDecision(env: NodeJS.ProcessEnv, allowed: boolean): void {
  if (allowed) env.GOAT2_DEV_INSPECT = "1";
  else delete env.GOAT2_DEV_INSPECT;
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
