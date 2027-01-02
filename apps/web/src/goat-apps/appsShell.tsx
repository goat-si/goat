// What installed apps add to the workspace shell (rail icons, the More popover's rows, the sidebar section, the composer's
// chips), as one chunk that deferredApps.ts loads after the first frame.
import { onAccountBoundary } from "../host/hostIdentity.ts";
import type { Transport } from "../host/transport.ts";
import { onHostedHttpReady } from "../hosted/hostedHttp.ts";
import { AppComposerChipStrip } from "./AppComposerChipStrip.tsx";
import { answerAppPageRequest } from "./appPageRequests.ts";
import * as chips from "./composerAppChips.ts";
import { GoatAppPages } from "./GoatAppPages.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { onOpenGoatAppsHub } from "./navigation.ts";
import { railAppsModel, type AppsUi } from "./railApps.tsx";
import { ReleaseUpdateDialog } from "./ReleaseUpdateDialog.tsx";
import { SidebarApps } from "./SidebarApps.tsx";

/** Keeps the installed apps current and answers requests for the Apps hub until the returned stop runs. */
function follow(transport: Transport | undefined, ui: AppsUi): () => void {
  const reset = () => goatAppsStore.reset();
  const reload = () => { void goatAppsStore.refresh(); };
  const stops = [
    onAccountBoundary(() => { reset(); goatAppsStore.ensureLoaded(); }),
    onHostedHttpReady(reload),
    transport?.onState((state) => { if (state === "open") reload(); }),
    transport?.onFrame((frame) => goatAppsStore.hostEvent(frame)),
    onOpenGoatAppsHub(() => ui.set({ mode: "apps" })),
    () => { goatAppsStore.onPageRequest = null; },
  ];
  goatAppsStore.onPageRequest = (request) => { void answerAppPageRequest(ui, request); };
  goatAppsStore.ensureLoaded();
  return () => {
    for (const stop of stops) stop?.();
    reset();
  };
}

export const appsShell = { store: goatAppsStore, follow, railAppsModel, SidebarApps, chips, AppComposerChipStrip, GoatAppPages, ReleaseUpdateDialog };
