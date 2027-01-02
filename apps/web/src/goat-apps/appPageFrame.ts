// The frame of one app page and its session on the host: opening and renewing the session, and everything that is attached to
// the iframe while it runs. GoatAppPages.tsx draws it.
import { scheduleDoubleRafReveal } from "@goat2/client";
import type { ArtifactRender } from "@goat2/contracts-rs";
import { artifactRenderShell } from "../artifacts/api.ts";
import { attachHostedDocument, HOSTED_DOCUMENT_LOADS, readHostedRender } from "../artifacts/ArtifactFrame.tsx";
import { acquireBrowserSurfaceActivity, useBrowserSurfaceStore } from "../browser/browserSurfaceStore.ts";
import { composerDraftKeyForThread } from "../composer/composerDraftStore.ts";
import { hostedHttp, isHostedWeb } from "../hosted/hostedHttp.ts";
import { GOAT2_NEW_THREAD_DRAFT_ID } from "../newThreadDraft.ts";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import { attachGoatAppBridge, PAGE_FINISHES } from "./appBridge.ts";
import type { FrameSession } from "./appEvents.ts";
import { APPS_PAGE, noteAppPageCall, noteAppPageDead, noteAppPageHeard, noteAppPageHost, noteAppPageSettles, noteAppPageVisibility, noteUnsavedInput, pageKey, type AppPage } from "./appPages.ts";
import { closeGoatAppRender, finishGoatAppRender, getGoatApp, openGoatAppRender, resolveAppsHttpTransport, submitAppToolResult } from "./appsApi.ts";
import { attachAppComposerChip } from "./composerAppChips.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { attachSidebarDocument } from "./sidebarFrame.ts";
import { sidebarDeclaration } from "./sidebarItems.ts";
import type { AppOpenRender, ComposerAppChip } from "./types.ts";

export interface PageSession {
  /** The page's number on the host, which changes when its session is renewed. */
  generation: number | null;
  /** Lets the page be drawn until it has loaded, also when nobody looks at it. */
  loaded: (() => void) | null;
}

export const isInjected = (page: AppPage) => sidebarDeclaration(page.app) !== null;

export function openPage({ app, place, threadId }: AppPage, signal?: AbortSignal) {
  const { hostKnowsThreads } = goatAppsStore.getSnapshot();
  return openGoatAppRender(app.manifest.id, artifactRenderShell(), {
    transport: resolveAppsHttpTransport(), signal, place: { slot: place === APPS_PAGE ? "tab" : "right_dock", threadId: hostKnowsThreads ? threadId : null },
  });
}

/** A new session for the same page. Null: the page on screen is not the app that the host has now. */
async function renewPage(page: AppPage, render: AppOpenRender, session: PageSession, iframe: HTMLIFrameElement): Promise<FrameSession | null> {
  const appId = page.app.manifest.id;
  const owner = goatAppsStore.generation;
  const again = await openPage(page);
  if (!again.ok) {
    if (again.code === "network_error" || again.code === "host_unavailable") throw new Error(again.code);
    return null;
  }
  const transport = resolveAppsHttpTransport();
  const { bridgeHandle, frameGeneration, versionId, capabilities, app: opened } = again.value;
  // An older host is asked after the new session exists, so that a right that was taken away meanwhile counts.
  const asked = opened ? null : await getGoatApp(appId, transport);
  const installed = asked?.ok ? asked.value : opened;
  // Meanwhile the page can have gone, and the window can show the apps of another host.
  const isOpen = iframe.isConnected && owner === goatAppsStore.generation;
  if (isOpen && opened) goatAppsStore.show(opened);
  // The page on screen has to be the same app with the same rights. Any other opens as a new page.
  const same = installed && pageKey(installed) === pageKey(page.app) && versionId === render.versionId && JSON.stringify(capabilities) === JSON.stringify(render.capabilities);
  if (!isOpen || !same || !bridgeHandle) {
    void closeGoatAppRender(appId, frameGeneration, transport);
    if (isOpen) void goatAppsStore.refresh();
    return null;
  }
  session.generation = frameGeneration;
  return { bridgeHandle, frameGeneration };
}

function attachChip({ id, place }: AppPage, chip: ComposerAppChip): void {
  const isOnAppsPage = place === APPS_PAGE;
  // The message on screen is not that of a full tab that nobody looks at.
  if (isOnAppsPage && !useBrowserSurfaceStore.getState().byTabId[id]?.visible) throw new Error("not_shown");
  const thread = parseScopedThreadKey(place)?.threadId ?? null;
  // A chip of the full tab goes to the message on screen, and every other one to the message of the page's thread.
  attachAppComposerChip(chip, isOnAppsPage ? null : composerDraftKeyForThread(thread === GOAT2_NEW_THREAD_DRAFT_ID ? null : thread));
  goatAppsStore.noteSelectionChip(id, chip.label, chip.summary);
}

function attachBridge(iframe: HTMLIFrameElement, page: AppPage, render: AppOpenRender, session: PageSession, documentLoads: number): () => void {
  const { id, app, load } = page;
  const transport = resolveAppsHttpTransport();
  let told = Promise.resolve<boolean | null>(true);
  const tellsHost = () => noteAppPageHost(id, load, (finishing) => {
    iframe.dispatchEvent(new CustomEvent(PAGE_FINISHES, { detail: finishing }));
    // One after the other: the person can open the page again while the host still hears that it ends.
    told = told.then(() => session.generation === null || finishGoatAppRender(app.manifest.id, session.generation, finishing, transport));
    return told;
  });
  tellsHost();
  return attachGoatAppBridge(iframe, {
    appId: app.manifest.id,
    pageId: id,
    storageAllowed: (render.capabilities.storage ?? app.permissions.storage) === true,
    composerChipAllowed: (render.composerChip ?? render.capabilities.composerChip ?? app.permissions.composerChip) === true,
    toolsAllowed: render.tools === true,
    waitsTogether: goatAppsStore.getSnapshot().hostKnowsThreads,
    base: transport?.base ?? null,
    bridgeHandle: render.bridgeHandle ?? "",
    frameGeneration: render.frameGeneration,
    renewSession: async () => {
      const renewed = await renewPage(page, render, session, iframe);
      // The host heard only for the session before that the page is finishing.
      if (renewed) tellsHost();
      return renewed;
    },
    fetcher: transport?.fetcher,
    rpcTransport: transport,
    documentLoads,
    onComposerChip: (chip) => attachChip(page, chip),
    onUnsavedInput: (unsaved) => noteUnsavedInput(id, load, unsaved),
    onSettles: (at, last) => noteAppPageSettles(id, load, at, last),
    onVisibility: (tell) => noteAppPageVisibility(id, load, tell),
    onVisibilityHeard: () => noteAppPageHeard(id, load),
    onEnd: () => noteAppPageDead(id, load),
    onCall: () => {
      noteAppPageCall(id);
      return acquireBrowserSurfaceActivity(id);
    },
    onToolResultSubmit: (payload) => submitAppToolResult(payload, transport),
  });
}

/** Runs a page in its iframe until the returned stop. `paused`: what the person reads when its document does not come. */
export function attachPage(iframe: HTMLIFrameElement, page: AppPage, render: AppOpenRender, session: PageSession, on: {
  readonly shown: () => void;
  readonly failed: (message: string) => void;
  readonly paused: string;
}): () => void {
  const transport = resolveAppsHttpTransport();
  const hosted = isHostedWeb() ? hostedHttp() : null;
  const isOwnDocument = isInjected(page);
  const targetLoads = hosted || isOwnDocument ? HOSTED_DOCUMENT_LOADS : 1;
  const stops = [attachBridge(iframe, page, render, session, targetLoads)];
  if (isOwnDocument && transport) stops.push(attachSidebarDocument(iframe, page.app, page.place, transport, render.renderUrl, () => on.failed(on.paused)));
  else if (hosted) stops.push(attachHostedDocument(iframe, readHostedRender(hosted, render as unknown as ArtifactRender), on.failed));
  let loads = 0;
  let cancelReveal: (() => void) | null = null;
  const onLoad = () => {
    loads += 1;
    if (loads !== targetLoads) return;
    session.loaded?.();
    cancelReveal?.();
    cancelReveal = scheduleDoubleRafReveal(on.shown);
  };
  iframe.addEventListener("load", onLoad);
  return () => {
    cancelReveal?.();
    iframe.removeEventListener("load", onLoad);
    for (const stop of stops) stop();
  };
}
