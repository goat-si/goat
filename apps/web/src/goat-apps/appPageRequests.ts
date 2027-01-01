// What a window does when an agent needs the page of an app: it gives the agent's own thread the page, and leaves every
// other thread, the view and the focus as they are.
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { goatAppSurface, goatAppSurfaceId } from "../rightPanelContentTabs.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { appPageId, APPS_PAGE, askForAppPage, isAppPageOutdated, reloadAppPage, unsavedInputOf, useAppPages } from "./appPages.ts";
import { answerPageRequest } from "./appsApi.ts";
import { goatAppsStore, type AppPageRequest } from "./GoatAppsStore.ts";
import type { AppsUi } from "./railApps.tsx";

/** Below this width the panel lies over the thread (rightPanelLayout.ts), so only the person opens it. */
const SHEET = "(max-width: 980px)";
/** Lets the window that fits best take a request first. The host gives it to one window only. */
const STEP_MS = 120;

function turnOf(ui: AppsUi, id: string, threadId: string | null): number {
  if (useAppPages.getState().pages[id]) return 0;
  if (threadId !== null && ui.get().threadId === threadId) return 1;
  if (document.hasFocus()) return 2;
  return document.visibilityState === "visible" ? 3 : 4;
}

/** Whether the person is busy in the panel of the thread on screen, which then keeps what it shows. */
const isPersonInPanel = () => document.activeElement?.closest("[data-right-panel], [data-goat-app-pages], [data-browser-host-root]") != null;

/** `shows`: the panel of the thread opens with the app. Otherwise the app only gets a tab there. */
function givePage(threadId: string, tab: { readonly appId: string; readonly title: string }, shows: boolean): void {
  const ref = rightPanelThreadRef(threadId);
  if (shows) return useRightPanelStore.getState().openGoatApp(ref, tab);
  const surface = goatAppSurface(tab);
  useRightPanelStore.setState(({ byThreadKey }) => {
    const panel = selectThreadRightPanelState(byThreadKey, ref);
    if (panel.surfaces.some((entry) => entry.id === surface.id)) return {};
    return { byThreadKey: { ...byThreadKey, [scopedThreadKey(ref)]: { ...panel, surfaces: [...panel.surfaces, surface], activeSurfaceId: panel.activeSurfaceId ?? surface.id } } };
  });
}

function closePage(appId: string, threadId: string | null): void {
  if (threadId === null) goatAppsStore.closeTab(appId);
  else useRightPanelStore.getState().closeSurface(rightPanelThreadRef(threadId), goatAppSurfaceId(appId));
}

export async function answerAppPageRequest(ui: AppsUi, { request, app, threadId, open, show }: AppPageRequest): Promise<void> {
  const { id: appId, name } = app.manifest;
  const place = threadId === null ? APPS_PAGE : scopedThreadKey(rightPanelThreadRef(threadId));
  const id = appPageId(place, appId);
  if (!open) {
    if (request === null || unsavedInputOf(id) !== "yes") closePage(appId, threadId);
    else await answerPageRequest(request, "unsaved_input");
    return;
  }
  const turn = turnOf(ui, id, threadId);
  if (turn > 0) await new Promise((resolve) => setTimeout(resolve, turn * STEP_MS));
  if (request !== null && !(await answerPageRequest(request))) return;
  if (isAppPageOutdated(id)) {
    if (request !== null && unsavedInputOf(id) === "yes") return void (await answerPageRequest(request, "outdated_page"));
    reloadAppPage(id);
  }
  if (threadId === null) goatAppsStore.openTab(appId, false);
  else {
    const isOnScreen = ui.get().threadId === threadId && ui.get().mode === "threads";
    const shows = show && !(isOnScreen && (isPersonInPanel() || matchMedia(SHEET).matches));
    givePage(threadId, { appId, title: name }, shows);
  }
  askForAppPage(place, appId);
}
