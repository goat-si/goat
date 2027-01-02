// Draws the running pages of apps in one fixed place of the window, over the panel or the full tab that shows them, as
// Goat2BrowserHost.tsx does with browser tabs. They are not inside that panel, because it goes when the person looks elsewhere.
import { useRef, useState, type CSSProperties } from "react";
import { useShallow } from "zustand/react/shallow";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "@goat2/client";
import "../i18n/groups/goatApps.ts";
import { ARTIFACT_SHELL_PATH, resolveRenderUrl } from "../artifacts/ArtifactFrame.tsx";
import { acquireBrowserSurfaceActivity, useBrowserSurfaceStore, type BrowserSurfaceRect } from "../browser/browserSurfaceStore.ts";
import { RENDERING_HIDDEN_BROWSER_WEBVIEW_OPACITY, resolveHostedBrowserWebviewWrapperStyle } from "../browser/hostedBrowserWebviewStyle.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { isHostedWeb } from "../hosted/hostedHttp.ts";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { attachPage, isInjected, openPage, type PageSession } from "./appPageFrame.ts";
import { requestWorkspaceFocus } from "../lib/workspaceFocus.ts";
import { attachAppPageView } from "./appPageView.ts";
import { appPageOpened, noteAppPageFailed, reloadAppPage, startAppPages, useAppPages, type AppPage } from "./appPages.ts";
import { closeGoatAppRender, resolveAppsHttpTransport } from "./appsApi.ts";
import { keepTypingFocus } from "./keepTypingFocus.ts";
import type { AppOpenRender } from "./types.ts";
import "./appPages.css";

/** The size of a page that was never on screen, as a browser tab of an agent has it. */
const UNSEEN = { width: 1280, height: 800 };

export function GoatAppPages() {
  const client = useOptionalHostClient();
  const t = useWebT();
  const pages = useAppPages((state) => state.pages);
  const isSaving = useAppPages((state) => state.isSaving);
  const attach = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return undefined;
    const stops = [startAppPages(client), keepTypingFocus(node)];
    return () => { for (const stop of stops) stop(); };
  });
  // Always in the same order: an iframe that moves in the document loads again.
  const inOrder = Object.values(pages).toSorted((a, b) => (a.id < b.id ? -1 : 1));
  return (
    <div ref={attach} data-goat-app-pages="" style={{ display: "contents" }}>
      {inOrder.map((page) => <HostedAppPage key={page.id} page={page} />)}
      {isSaving ? <div className="goat-app-saving" role="status">{t("goatApps.frame.saving")}</div> : null}
    </div>
  );
}

function HostedAppPage({ page }: { readonly page: AppPage }) {
  const { id } = page;
  const { rect, visible, zIndex } = useBrowserSurfaceStore(useShallow((state) => {
    const shown = state.byTabId[id];
    return { rect: shown?.rect ?? null, visible: shown?.visible ?? false, zIndex: shown?.zIndex ?? 30 };
  }));
  // A page that loads or answers a call has to be drawn, or its frames and timers stand still.
  const isBusy = useBrowserSurfaceStore((state) => (state.activityByTabId[id] ?? 0) > 0);
  const isLeft = useAppPages((state) => state.left[id] !== undefined);
  const active = visible && rect !== null;
  const isBack = useAppPages((state) => state.back[id] !== undefined);
  const isChanging = useAppPages((state) => (state.changing[page.app.manifest.id] ?? 0) > 0);
  const hiddenSize: Pick<BrowserSurfaceRect, "width" | "height"> = rect ?? UNSEEN;
  const style: CSSProperties = {
    ...resolveHostedBrowserWebviewWrapperStyle({ active, renderingActive: isBusy, rect, hiddenSize, zIndex }),
    // This alone keeps the focus away. Without an area the page cannot have it.
    ...(isLeft && !active && !isBusy && { display: "none" }),
    ...(isBack && active && { opacity: RENDERING_HIDDEN_BROWSER_WEBVIEW_OPACITY }),
  };
  return (
    <div className="goat-app-page" data-goat-app-page={id} data-goat-app-id={page.app.manifest.id} data-goat-app-place={page.place}
      data-goat-app-thread={page.threadId ?? undefined} data-goat-app-load={page.load} inert={!active} style={style}>
      <LoadedAppPage key={page.load} page={page} isChanging={isChanging} />
    </div>
  );
}

/** One loaded page. Loading it again makes a new one. */
function LoadedAppPage({ page, isChanging }: { readonly page: AppPage; readonly isChanging: boolean }) {
  const { app } = page;
  const t = useWebT();
  const { shown, openError, openRender, resolvedRenderSrc, attachSession, attachFrame, attachView } = useAppRender(page);
  return (<>
    <div ref={attachSession} className="goat-app-page-body" inert={isChanging}>
      {openError ? (
        <div className="goat-app-dock-empty" role="alert" data-goat-app-open-error="">
          <p className="goat-app-dock-empty-title">{app.manifest.name}</p>
          <p className="goat-app-dock-empty-body">{openError}</p>
          <div className="goat-app-dock-empty-actions">
            <button type="button" className="goat-app-btn-secondary" onClick={() => reloadAppPage(page.id)}>
              {t("goatApps.actions.reload")}
            </button>
          </div>
        </div>
      ) : openRender && resolvedRenderSrc && appViews(page) ? (
        <div key={openRender.frameGeneration} ref={attachView} className="goat-app-iframe goat-app-view" data-goat-app-frame={app.manifest.id}
          data-shown={shown ? "true" : "false"} role="group" tabIndex={0} aria-label={app.manifest.name}/>
      ) : openRender && resolvedRenderSrc ? (
        <iframe key={openRender.frameGeneration} ref={attachFrame}
          className="goat-app-iframe" data-goat-app-frame={app.manifest.id}
          data-frame-generation={openRender.frameGeneration} data-shown={shown ? "true" : "false"}
          title={app.manifest.name}
          sandbox={app.permissions.network ? "allow-scripts allow-forms" : "allow-scripts"}
          allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY} referrerPolicy="no-referrer" src={resolvedRenderSrc}/>
      ) : null}
    </div>
    {isChanging ? <div className="goat-app-page-changing" role="status">{t("goatApps.update.updating")}</div> : null}
  </>);
}

/** Where main draws the page, in the desktop app. An iframe stays for a page that GOAT writes into a shell itself, and for an app
    with the network permission, which the session of these pages does not have. */
const appViews = (page: AppPage) => (isHostedWeb() || isInjected(page) || page.app.permissions.network ? undefined : window.goat2Desktop?.appPages);

function useAppRender(page: AppPage) {
  const { id, app, load } = page;
  const t = useWebT();
  const session = useRef<PageSession>({ generation: null, loaded: null });
  const [shown, setShown] = useState(false);
  const [openRender, setOpenRender] = useState<AppOpenRender | null>(null);
  const [openError, setOpenError] = useState<string | null>(null);
  const transport = resolveAppsHttpTransport();
  const isShell = isHostedWeb() || isInjected(page);
  const resolvedRenderSrc = openRender && (isShell ? ARTIFACT_SHELL_PATH : resolveRenderUrl(openRender.renderUrl, transport?.base ?? null));
  /** The page shows why, and the next agent that needs it loads it again. */
  const failed = (message: string) => {
    session.current.loaded?.();
    noteAppPageFailed(id, load);
    setOpenError(message);
  };

  // React 19 ref cleanup with stable callback identity: runs once per load of the page (never re-runs on state updates).
  const attachSession = useStableCallback((container: HTMLDivElement | null) => {
    if (!container) return undefined;
    const controller = new AbortController();
    const loaded = acquireBrowserSurfaceActivity(id);
    session.current.loaded = loaded;
    void openPage(page, controller.signal).then((res) => {
      if (controller.signal.aborted) return;
      if (!res.ok) return failed(res.message);
      session.current.generation = res.value.frameGeneration;
      // This window may not have heard yet of the rights that the page was opened with. It has to know them to tell when
      // the page has to go.
      if (res.value.app) appPageOpened(id, load, res.value.app);
      setOpenRender(res.value);
    });
    const close = () => {
      const { generation } = session.current;
      if (generation !== null) void closeGoatAppRender(app.manifest.id, generation, transport);
      session.current.generation = null;
    };
    // A window that loads again takes its pages with it, and the host would count them as open for a while.
    window.addEventListener("pagehide", close, { signal: controller.signal });
    return () => {
      controller.abort();
      loaded();
      close();
    };
  });

  // React 19 ref cleanup with stable callback identity: attaches everything once per iframe key.
  const attachFrame = useStableCallback((iframe: HTMLIFrameElement | null) => (iframe && openRender
    ? attachPage(iframe, page, openRender, session.current, { shown: () => setShown(true), failed, paused: t("goatApps.sidebar.paused") })
    : undefined));

  // Each session of a page has a name of its own in main, so that a late word about the last one is not taken for this one.
  const attachView = useStableCallback((slot: HTMLElement | null) => {
    const views = appViews(page);
    return slot && views && resolvedRenderSrc
      ? attachAppPageView(views, slot, { page: id + "#" + openRender?.frameGeneration, app: app.manifest.id, name: app.manifest.name, thread: page.threadId === null ? null : page.place, url: resolvedRenderSrc, allowForms: app.permissions.network === true }, {
        attachFrame, failed: () => failed(t("goatApps.frame.stopped")), leftNowhere: () => requestWorkspaceFocus({ area: "composer" }),
      })
      : undefined;
  });

  return { shown, openError, openRender, resolvedRenderSrc, attachSession, attachFrame, attachView };
}
