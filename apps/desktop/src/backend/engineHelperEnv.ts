// The SDK engine helper (lane P2-S, apps/engine-helper: Cursor, OpenCode, Muse, and the Slack sidecars)
// ships in the packaged app as Contents/Resources/engine-helper/{package.json,dist,node_modules}, SDKs
// unbundled. The host starts one helper per thread on the Node the app ships beside it
// (helperNodeRuntime.ts), so the app's binary never runs as Node for it. A bundle without that runtime
// falls back to the app's own Electron binary as Node, the way GOAT v1 runs its server (v1
// apps/desktop/src/backend/DesktopBackendConfiguration.ts: process.execPath with ELECTRON_RUN_AS_NODE);
// then the host sets ELECTRON_RUN_AS_NODE on the helper child only (GOAT2_ENGINE_HELPER_RUN_AS_NODE,
// goat2-engine-sdk HelperLaunch::from_env) and the RunAsNode fuse has to stay on.
import { join } from "node:path";

import { bundledHelperNodePath } from "./helperNodeRuntime.ts";

export const ENGINE_HELPER_ENV_NAMES = [
  "GOAT2_ENGINE_HELPER_ENTRY",
  "GOAT2_ENGINE_HELPER_NODE",
  "GOAT2_ENGINE_HELPER_RUN_AS_NODE",
] as const;

export interface EngineHelperLocation {
  readonly packaged: boolean;
  readonly resourcesPath: string;
  /** The app's Electron binary (process.execPath). */
  readonly execPath: string;
  readonly exists: (path: string) => boolean;
  /** Defaults to process.platform. */
  readonly platform?: NodeJS.Platform;
}

export type EngineHelperRuntime = "standalone-node" | "electron-run-as-node";

/**
 * Points the host at the bundled helper. A packaged app always uses its own bundle: inherited values
 * are dropped, and a bundle without the helper leaves the three names unset (the host then does not
 * register the helper engines). An unpackaged run keeps whatever the developer set.
 * Returns the helper entry the host will use, or null.
 */
export function applyEngineHelperEnv(env: NodeJS.ProcessEnv, location: EngineHelperLocation): string | null {
  if (!location.packaged) return env.GOAT2_ENGINE_HELPER_ENTRY ?? null;
  for (const name of ENGINE_HELPER_ENV_NAMES) delete env[name];
  const entry = join(location.resourcesPath, "engine-helper", "dist", "main.js");
  if (!location.exists(entry)) return null;
  env.GOAT2_ENGINE_HELPER_ENTRY = entry;
  const node = bundledHelperNodePath(location.resourcesPath, location.platform);
  if (location.exists(node)) {
    env.GOAT2_ENGINE_HELPER_NODE = node;
  } else {
    env.GOAT2_ENGINE_HELPER_NODE = location.execPath;
    env.GOAT2_ENGINE_HELPER_RUN_AS_NODE = "1";
  }
  return entry;
}

/** Which runtime the host will start the helper on, after applyEngineHelperEnv; null without a helper. */
export function engineHelperRuntime(env: NodeJS.ProcessEnv): EngineHelperRuntime | null {
  if (env.GOAT2_ENGINE_HELPER_ENTRY === undefined) return null;
  return env.GOAT2_ENGINE_HELPER_RUN_AS_NODE === "1" ? "electron-run-as-node" : "standalone-node";
}
