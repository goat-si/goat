// The Node runtime a packaged app ships for its Node helpers: <resources>/node/bin/node (Windows
// <resources>\node\node.exe), the layout a server install already uses beside goat2-host
// (goat2-engine-api process::bundled_node). A helper started on it does not need the app's own binary in
// run-as-node mode, so the RunAsNode fuse can be turned off once every bundled helper uses it
// (scripts/verify-electron-fuses.ts refuses a fuse-off app with a helper but no runtime).
import { join } from "node:path";

export function bundledHelperNodePath(resourcesPath: string, platform: NodeJS.Platform = process.platform): string {
  return platform === "win32" ? join(resourcesPath, "node", "node.exe") : join(resourcesPath, "node", "bin", "node");
}
