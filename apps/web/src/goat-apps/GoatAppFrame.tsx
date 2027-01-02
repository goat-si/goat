// The place an app's page is drawn in. The page itself runs in GoatAppPages.tsx and goes on without this.
import { useState, type ReactNode } from "react";
import { BrowserSurfaceSlot } from "../browser/BrowserSurfaceSlot.tsx";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { appPageId, askForAppPage, forgetEndedAppPage, pageKey, reloadAppPage, useAppPages } from "./appPages.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { InstalledGoatApp } from "./types.ts";

export interface GoatAppFrameProps {
  readonly app: InstalledGoatApp;
  /** APPS_PAGE, or the key of the right panel. */
  readonly place: string;
  readonly slot: "right_dock" | "tab";
  /** False while the panel is closing. */
  readonly visible: boolean;
  /** What an app without a page shows here. */
  readonly noPage: ReactNode;
}

const ENDED = { no: "goatApps.frame.ended", maybe: "goatApps.frame.ended", yes: "goatApps.frame.endedUnsaved", change: "goatApps.frame.endedNotStored" } as const;

export function reloadGoatAppPage(place: string, app: InstalledGoatApp): void {
  const appId = app.manifest.id;
  const id = appPageId(place, appId);
  // An older host gives no revisions, so what it knows now has to be asked.
  if (app.revision === undefined) void goatAppsStore.refreshApp(appId);
  if (useAppPages.getState().pages[id]) reloadAppPage(id);
  else askForAppPage(place, appId);
}

/** Needs the place and the id of the app as its key. */
export function GoatAppFrame(props: GoatAppFrameProps) {
  const { slot, place } = props;
  const t = useWebT();
  const appId = props.app.manifest.id;
  const id = appPageId(place, appId);
  const page = useAppPages((state) => state.pages[id]);
  const ended = useAppPages((state) => state.ended[id]);
  const [asked, setAsked] = useState(false);
  const ask = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return;
    // It would fail to store again, and closing the app would never end.
    if (ended?.unsaved !== "change") askForAppPage(place, appId);
    setAsked(true);
  });
  // The app as the host had it when it opened the page.
  const app = page?.app ?? props.app;
  const { name } = app.manifest;
  const endedIsDanger = ended?.unsaved === "yes" || ended?.unsaved === "change";
  const notice = ended ? (
    <div
      className={endedIsDanger ? "goat-app-inline-error goat-app-surface-banner" : "goat-app-inline-notice goat-app-surface-banner"}
      role={endedIsDanger ? "alert" : "status"}
      data-goat-app-ended={ended.unsaved}
      data-goat-app-notice-tone={endedIsDanger ? "danger" : "neutral"}
    >
      <span>{t(ENDED[ended.unsaved], { name })}</span>
      <button type="button" className="goat-app-btn-secondary" onClick={() => forgetEndedAppPage(id)}>{t("goatApps.actions.close")}</button>
    </div>
  ) : null;
  if (!app.manifest.ui) return <>{notice}{props.noPage}</>;
  const changed = page !== undefined && pageKey(page.app) !== pageKey(props.app);
  const reload = () => reloadGoatAppPage(place, props.app);
  return (
    <section
      className="goat-app-surface"
      data-goat-app-surface={appId}
      data-goat-app-slot={slot}
      aria-label={name}
    >
      {notice}
      {changed ? (
        <div
          className="goat-app-inline-error goat-app-surface-banner"
          role="alert"
          data-goat-app-changed=""
          data-goat-app-notice-tone="danger"
        >
          <span>{t("goatApps.frame.changed", { name })}</span>
          <button type="button" className="goat-app-btn-secondary" onClick={reload}>{t("goatApps.actions.reload")}</button>
        </div>
      ) : null}

      <div ref={ask} className="goat-app-frame-host">
        {page ? <BrowserSurfaceSlot tabId={id} visible={props.visible} className="goat-app-frame-slot" /> : asked ? (
          <div className="goat-app-dock-empty">
            <button type="button" className="goat-app-btn-secondary" onClick={reload}>{t("goatApps.actions.open")}</button>
          </div>
        ) : null}
      </div>
    </section>
  );
}
