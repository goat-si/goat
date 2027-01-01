// The bar of an app and the place its page is drawn in. The page itself runs in GoatAppPages.tsx and goes on without this.
import { useState, type ReactNode } from "react";
import { BrowserSurfaceSlot } from "../browser/BrowserSurfaceSlot.tsx";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { appPageId, askForAppPage, forgetEndedAppPage, pageKey, reloadAppPage, useAppPages } from "./appPages.ts";
import { goatAppsStore, useGoatAppSelectionChip } from "./GoatAppsStore.ts";
import { AppKindIcon, DockPanelIcon, FullTabIcon, RefreshGlyph, ShieldCheckIcon } from "./GoatAppsIcons.tsx";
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
  readonly onOpenPermissions?: (() => void) | undefined;
  readonly onOpenInRightDock?: (() => void) | undefined;
  readonly onOpenFullTab?: (() => void) | undefined;
}

const ENDED = { no: "goatApps.frame.ended", maybe: "goatApps.frame.ended", yes: "goatApps.frame.endedUnsaved", change: "goatApps.frame.endedNotStored" } as const;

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
  const activeSelection = useGoatAppSelectionChip(id);
  const { name } = app.manifest;
  const notice = ended ? (
    <div className="goat-app-inline-error" role="status" data-goat-app-ended={ended.unsaved}>
      <span>{t(ENDED[ended.unsaved], { name })}</span>{" "}
      <button type="button" className="goat-app-btn-secondary" onClick={() => forgetEndedAppPage(id)}>{t("goatApps.actions.close")}</button>
    </div>
  ) : null;
  if (!app.manifest.ui) return <>{notice}{props.noPage}</>;
  const changed = page !== undefined && pageKey(page.app) !== pageKey(props.app);
  const reload = () => {
    // An older host gives no revisions, so what it knows now has to be asked.
    if (props.app.revision === undefined) void goatAppsStore.refreshApp(appId);
    if (page) reloadAppPage(id);
    else askForAppPage(place, appId);
  };
  return (
    <section
      className="goat-app-surface"
      data-goat-app-surface={appId}
      data-goat-app-slot={slot}
      aria-label={name}
    >
      <header className="goat-app-surface-bar">
        <div className="goat-app-surface-identity">
          <span className="goat-app-icon-slot">
            <AppKindIcon icon={app.manifest.ui.icon ?? "apps"} size={15} />
          </span>
          <span className="goat-app-surface-name">{name}</span>
          <span className="goat-app-meta-quiet">
            {app.manifest.level === 2 ? t("goatApps.level2Short") : t("goatApps.level1Short")}
          </span>
          {app.remix?.active ? (
            <span className="goat-app-signal-tag" data-remix-badge="">
              {t("goatApps.remix.badge")}
            </span>
          ) : null}
        </div>

        <div className="goat-app-surface-signals">
          {activeSelection ? (
            <span className="goat-app-chip-badge" data-live-selection-chip="">
              {t("goatApps.frame.chipAttached", { label: activeSelection.label })}
            </span>
          ) : null}
        </div>

        <div className="goat-app-surface-actions">
          {props.onOpenPermissions ? (
            <button type="button" className="goat-app-icon-btn"
              aria-label={t("goatApps.permissions.title")}
              onClick={props.onOpenPermissions}>
              <ShieldCheckIcon size={14} />
            </button>
          ) : null}
          {slot === "tab" && props.onOpenInRightDock ? (
            <button type="button" className="goat-app-icon-btn"
              aria-label={t("goatApps.actions.openInDock")}
              onClick={props.onOpenInRightDock}>
              <DockPanelIcon size={14} />
            </button>
          ) : null}
          {slot === "right_dock" && props.onOpenFullTab ? (
            <button type="button" className="goat-app-icon-btn"
              aria-label={t("goatApps.actions.openFullTab")}
              onClick={props.onOpenFullTab}>
              <FullTabIcon size={14} />
            </button>
          ) : null}
          <button type="button" className="goat-app-icon-btn" aria-label={t("goatApps.actions.reload")} onClick={reload}>
            <RefreshGlyph size={14} />
          </button>
        </div>
      </header>

      {notice}
      {changed ? (
        <div className="goat-app-inline-error" role="alert" data-goat-app-changed="">
          <span>{t("goatApps.frame.changed", { name })}</span>{" "}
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
