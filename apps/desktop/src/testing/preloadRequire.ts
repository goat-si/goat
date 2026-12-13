// The require a preload test hands preload.cts in its VM: the local modules the preload bundles (the document viewer
// bridge), else the test's own electron mock.
import * as docViewerPreload from "../security/docViewerPreload.ts";

export function preloadRequire(electron: () => unknown): (id: string) => unknown {
  return (id) => (id === "./security/docViewerPreload.ts" ? docViewerPreload : electron());
}
