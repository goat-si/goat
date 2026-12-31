import { useWebT } from "../i18n/index.ts";
import { AppKindIcon, AppsGridIcon, CloseGlyph } from "./GoatAppsIcons.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { InstalledGoatApp } from "./types.ts";

export function GoatAppsTabBar({ openTabIds, activeTabId, installedById }: {
  readonly openTabIds: readonly string[];
  readonly activeTabId: string | null;
  readonly installedById: ReadonlyMap<string, InstalledGoatApp>;
}) {
  const t = useWebT();
  if (openTabIds.length === 0) return null;
  return (
    <div className="goat-apps-tabbar" role="tablist" aria-label={t("goatApps.tabs.aria")}>
      <button type="button" role="tab" aria-selected={activeTabId === null}
        className={activeTabId === null ? "goat-apps-tab goat-apps-tab-active" : "goat-apps-tab"}
        onClick={() => goatAppsStore.showHub()}>
        <AppsGridIcon size={13} />
        <span>{t("goatApps.hub.title")}</span>
      </button>
      {openTabIds.map((tabId) => {
        const tabApp = installedById.get(tabId);
        if (!tabApp) return null;
        const active = activeTabId === tabId;
        return (
          <div
            key={tabId}
            className={active ? "goat-apps-tab goat-apps-tab-active" : "goat-apps-tab"}
            data-full-tab={tabId}
          >
            <button type="button" role="tab" aria-selected={active} className="goat-apps-tab-select"
              onClick={() => goatAppsStore.openTab(tabId)}>
              <AppKindIcon icon={tabApp.manifest.ui?.icon ?? "apps"} size={13} />
              <span>{tabApp.manifest.name}</span>
            </button>
            <button type="button" className="goat-apps-tab-close"
              aria-label={t("goatApps.actions.closeTab", { name: tabApp.manifest.name })}
              onClick={() => goatAppsStore.closeTab(tabId)}>
              <CloseGlyph size={12} />
            </button>
          </div>
        );
      })}
    </div>
  );
}
