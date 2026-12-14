import type { LauncherFs } from "./externalLauncher.ts";

// The login shell triggers one parallel editor scan. Share its Applications and Toolbox listings,
// including reads still in progress. A refresh and an actual editor launch always get fresh paths.
export function editorScanFs(fs: LauncherFs): LauncherFs {
  const listings = new Map<string, Promise<readonly string[]>>();
  return {
    stat: (path) => fs.stat(path),
    realpath: (path) => fs.realpath(path),
    accessExecutable: (path) => fs.accessExecutable(path),
    readdir(dir) {
      const existing = listings.get(dir);
      if (existing) return existing;
      const pending = fs.readdir(dir).catch((error: unknown) => {
        listings.delete(dir);
        throw error;
      });
      listings.set(dir, pending);
      return pending;
    },
  };
}
