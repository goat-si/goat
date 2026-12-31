// What installed apps add to the workspace shell (rail icons, the More popover's rows, the sidebar section, the composer's
// chips), as one chunk that deferredApps.ts loads after the first frame.
import { onAccountBoundary } from "../host/hostIdentity.ts";
import type { Transport } from "../host/transport.ts";
import { onClearHostedAssetBlobs, onHostedHttpReady } from "../hosted/hostedHttp.ts";
import { AppComposerChipStrip } from "./AppComposerChipStrip.tsx";
import * as chips from "./composerAppChips.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { onOpenGoatAppsHub } from "./navigation.ts";
import { answerWindowRequest, railAppsModel, type AppsUi } from "./railApps.tsx";
import { SidebarApps } from "./SidebarApps.tsx";

/** Keeps the installed apps current and answers requests for the Apps hub until the returned stop runs. */
function follow(transport: Transport | undefined, ui: AppsUi): () => void {
  const reset = () => goatAppsStore.reset();
  const reload = () => { void goatAppsStore.refresh(); };
  const stops = [
    onAccountBoundary(() => { reset(); goatAppsStore.ensureLoaded(); }),
    onClearHostedAssetBlobs(reset),
    onHostedHttpReady(reload),
    transport?.onState((state) => { if (state === "open") reload(); }),
    transport?.onFrame((frame) => goatAppsStore.hostEvent(frame)),
    onOpenGoatAppsHub(() => ui.set({ mode: "apps" })),
    () => { goatAppsStore.onWindowRequest = null; },
  ];
  goatAppsStore.onWindowRequest = (request) => answerWindowRequest(ui, request);
  goatAppsStore.ensureLoaded();
  return () => {
    for (const stop of stops) stop?.();
    reset();
  };
}

export const appsShell = { store: goatAppsStore, follow, railAppsModel, SidebarApps, chips, AppComposerChipStrip };
