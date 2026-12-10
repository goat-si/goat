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

// Node options such as --inspect-brk / --inspect-wait open (and pause on) an inspector at startup, before any
// code of the process runs, so a guard inside the process cannot stop them. The packaged helper is the app's
// fuse-off Electron binary, which refuses them anyway; a stock Node (an unpackaged run, GOAT2_ENGINE_HELPER_NODE)
// does not. Node unquotes and unescapes NODE_OPTIONS ("--in\spect" is --inspect) and accepts underscores for
// dashes, so rewriting it safely would mean re-implementing its parser. Instead this fails closed: the check
// first deletes every quote and backslash (all Node's quoting can do is join or unescape characters), then any
// mention of an inspector option anywhere drops the whole variable, and the caller logs it. A NODE_OPTIONS that
// mentions none is passed on byte for byte.
const MENTIONS_INSPECTOR = /inspect|debug[-_]port/i;
const QUOTING = /["'\\]/g;

/** Whether NODE_OPTIONS could ask Node for an inspector (conservative: true for any mention). */
export function mentionsInspector(nodeOptions: string): boolean {
  return MENTIONS_INSPECTOR.test(nodeOptions.replace(QUOTING, ""));
}

/**
 * When the inspector is refused, removes NODE_OPTIONS if it mentions an inspector option, for the processes this
 * one starts. Returns whether it removed it.
 */
export function stripInspectOptions(env: NodeJS.ProcessEnv, allowed: boolean): boolean {
  if (allowed || env.NODE_OPTIONS === undefined || !mentionsInspector(env.NODE_OPTIONS)) return false;
  delete env.NODE_OPTIONS;
  return true;
}

// A packaged build turns Electron's EnableNodeOptionsEnvironmentVariable fuse off, so its own processes ignore
// NODE_OPTIONS. The host and engine helpers it starts may run a stock Node that does read it, and there
// --require, --import or --experimental-loader run code before GOAT does. So a packaged build that is not a
// debugging build drops NODE_OPTIONS whatever it holds. An unpackaged run and a debugging build keep the
// inspector-only rule above, so local hooks such as --enable-source-maps keep working while developing.
export type NodeOptionsScrub = "inspector" | "all" | null;

/** Applies the main process's NODE_OPTIONS decision for the host and its helpers. Returns what it removed. */
export function scrubNodeOptions(env: NodeJS.ProcessEnv, allowed: boolean, packaged: boolean): NodeOptionsScrub {
  if (packaged && !allowed) {
    if (env.NODE_OPTIONS === undefined) return null;
    delete env.NODE_OPTIONS;
    return "all";
  }
  return stripInspectOptions(env, allowed) ? "inspector" : null;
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
