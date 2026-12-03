// The browser helper (apps/browser-helper: headless Playwright/Chromium browser helper over stdio
// NDJSON) ships in the packaged app as Contents/Resources/browser-helper/{package.json,dist,node_modules}.
// The host starts the helper with the app's own Electron binary as Node, matching engineHelperEnv.ts,
// forgeHelperEnv.ts, and GOAT v1 (v1 apps/desktop/src/backend/DesktopBackendConfiguration.ts:
// process.execPath with ELECTRON_RUN_AS_NODE). The host sets ELECTRON_RUN_AS_NODE on the helper child
// only (GOAT2_BROWSER_HELPER_RUN_AS_NODE); the shell never sets ELECTRON_RUN_AS_NODE on the host.
import { join } from "node:path";

export const BROWSER_HELPER_ENV_NAMES = [
  "GOAT2_BROWSER_HELPER_ENTRY",
  "GOAT2_BROWSER_HELPER_NODE",
  "GOAT2_BROWSER_HELPER_RUN_AS_NODE",
] as const;

export interface BrowserHelperLocation {
  readonly packaged: boolean;
  readonly resourcesPath: string;
  /** The app's Electron binary (process.execPath). */
  readonly execPath: string;
  readonly exists: (path: string) => boolean;
}

/**
 * Points the host at the bundled browser helper. A packaged app always uses its own bundle: inherited
 * values are dropped, and a bundle without the helper leaves the three names unset (the host then
 * runs without a browser helper). An unpackaged run keeps whatever the developer set.
 * Returns the helper entry the host will use, or null.
 */
export function applyBrowserHelperEnv(env: NodeJS.ProcessEnv, location: BrowserHelperLocation): string | null {
  if (!location.packaged) return env.GOAT2_BROWSER_HELPER_ENTRY ?? null;
  for (const name of BROWSER_HELPER_ENV_NAMES) delete env[name];
  const entry = join(location.resourcesPath, "browser-helper", "dist", "main.js");
  if (!location.exists(entry)) return null;
  env.GOAT2_BROWSER_HELPER_ENTRY = entry;
  env.GOAT2_BROWSER_HELPER_NODE = location.execPath;
  env.GOAT2_BROWSER_HELPER_RUN_AS_NODE = "1";
  return entry;
}
