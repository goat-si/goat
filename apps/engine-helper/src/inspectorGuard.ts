// No inspector in an engine helper (owner 2026-11-30): a helper runs agent SDK code next to the person's
// provider tokens, so an inspector there is a bigger risk than in the app's main process. The Dev app's
// main process publishes its own decision as GOAT2_DEV_INSPECT ("1" only for a debugging build; see
// apps/desktop/src/inspectorGuard.ts) and the host passes it on. Without it, the helper ignores SIGUSR1
// (which would otherwise open Node's inspector, or end the process where Electron's fuse refuses one) and
// closes an inspector that --inspect or NODE_OPTIONS opened at startup.
import * as Inspector from "node:inspector";

export interface InspectorProcess {
  readonly env: NodeJS.ProcessEnv;
  on(event: "SIGUSR1", listener: () => void): unknown;
}

export interface InspectorControl {
  url(): string | undefined;
  close(): void;
}

/** Returns whether the guard is active (inspector refused). */
export function guardInspector(
  proc: InspectorProcess,
  log: (line: string) => void,
  inspector: InspectorControl = Inspector,
): boolean {
  if (proc.env["GOAT2_DEV_INSPECT"] === "1") return false;
  proc.on("SIGUSR1", () => log("engine-helper: ignored SIGUSR1 (no inspector)"));
  if (inspector.url() !== undefined) {
    inspector.close();
    log("engine-helper: closed an inspector opened at startup (no inspector)");
  }
  return true;
}
