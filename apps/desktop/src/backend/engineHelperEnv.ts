// The SDK engine helper (lane P2-S, apps/engine-helper: Cursor, OpenCode, Muse) ships in the
// packaged app as Contents/Resources/engine-helper/{package.json,dist,node_modules}, SDKs unbundled.
// The host starts one helper per thread with the app's own Electron binary as Node, the way GOAT v1
// runs its server (v1 apps/desktop/src/backend/DesktopBackendConfiguration.ts: process.execPath with
// ELECTRON_RUN_AS_NODE). The host sets ELECTRON_RUN_AS_NODE on the helper child only
// (GOAT2_ENGINE_HELPER_RUN_AS_NODE, goat2-engine-sdk HelperLaunch::from_env); the shell never sets
// ELECTRON_RUN_AS_NODE on the host.
import { join } from "node:path";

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
}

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
  env.GOAT2_ENGINE_HELPER_NODE = location.execPath;
  env.GOAT2_ENGINE_HELPER_RUN_AS_NODE = "1";
  return entry;
}
