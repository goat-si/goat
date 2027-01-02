// The require a preload test hands preload.cts in its VM: the local modules the preload bundles (the document viewer
// bridge, the macOS window button geometry, the auto-stage, update snooze, panel zoom, saved download, login offer and app page bridges), else the test's own electron mock.
import * as appPagesPreload from "../appPages/appPagesPreload.ts";
import * as autoStagePreload from "../cua/autoStagePreload.ts";
import * as channels from "../preview/channels.ts";
import * as loginOfferPreload from "../preview/loginOfferPreload.ts";
import * as docViewerPreload from "../security/docViewerPreload.ts";
import * as readySnoozePreload from "../updates/readySnoozePreload.ts";
import * as macosWindowButtons from "../window/macosWindowButtons.ts";
import * as panelZoomPreload from "../window/panelZoomPreload.ts";
import * as savedDownloadsPreload from "../window/savedDownloadsPreload.ts";

const BUNDLED: Readonly<Record<string, unknown>> = {
  "./appPages/appPagesPreload.ts": appPagesPreload,
  "./cua/autoStagePreload.ts": autoStagePreload,
  "./preview/channels.ts": channels,
  "./preview/loginOfferPreload.ts": loginOfferPreload,
  "./security/docViewerPreload.ts": docViewerPreload,
  "./updates/readySnoozePreload.ts": readySnoozePreload,
  "./window/macosWindowButtons.ts": macosWindowButtons,
  "./window/panelZoomPreload.ts": panelZoomPreload,
  "./window/savedDownloadsPreload.ts": savedDownloadsPreload,
};

export function preloadRequire(electron: () => unknown): (id: string) => unknown {
  return (id) => BUNDLED[id] ?? electron();
}
