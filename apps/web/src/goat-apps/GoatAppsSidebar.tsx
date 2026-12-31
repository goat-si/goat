import { useWebT } from "../i18n/index.ts";
import * as P from "../paper/parts.tsx";
import { AppKindIcon, AppsGridIcon, GitBranchIcon } from "./GoatAppsIcons.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { InstalledGoatApp } from "./types.ts";

export function GoatAppsSidebar({ installed, activeTabId, onImport }: {
  readonly installed: readonly InstalledGoatApp[];
  readonly activeTabId: string | null;
  readonly onImport: () => void;
}) {
  const t = useWebT();
  const visualApps = installed.filter(app => app.manifest.ui);
  return (
    <P.Sidebar>
      <nav className="goat-apps-sidebar" aria-label={t("goatApps.nav")} data-goat-apps-sidebar="">
        <div className="goat-apps-sidebar-top">
          <button type="button" className="goat-app-btn-keycap" data-open-github-import=""
            onClick={onImport}>
            <GitBranchIcon size={14} />
            <span>{t("goatApps.actions.importGitHub")}</span>
          </button>
        </div>

        <div className="goat-apps-sidebar-group">
          <button type="button"
            className={activeTabId === null ? "goat-apps-side-row goat-apps-side-row-selected" : "goat-apps-side-row"}
            data-apps-nav-hub=""
            onClick={() => goatAppsStore.showHub()}>
            <AppsGridIcon size={14} />
            <span className="goat-apps-side-row-label">{t("goatApps.hub.title")}</span>
            <span className="goat-app-meta-quiet">{installed.length}</span>
          </button>
        </div>

        {visualApps.length > 0 && <div className="goat-apps-sidebar-section-label">{t("goatApps.installed.heading")}</div>}
        <div className="goat-apps-sidebar-list" role="list">
          {installed.length === 0 ? (
            <p className="goat-apps-sidebar-empty">{t("goatApps.installed.emptyShort")}</p>
          ) : (
            visualApps.map((app) => {
              const active = activeTabId === app.manifest.id;
              return (
                <button key={app.manifest.id} type="button" role="listitem"
                  data-sidebar-app={app.manifest.id}
                  className={active ? "goat-apps-side-row goat-apps-side-row-selected" : "goat-apps-side-row"}
                  onClick={() => goatAppsStore.openTab(app.manifest.id)}>
                  <AppKindIcon icon={app.manifest.ui?.icon ?? "apps"} size={14} />
                  <span className="goat-apps-side-row-label">{app.manifest.name}</span>
                  {app.remix?.active ? (
                    <span className="goat-app-deviation-dot" aria-hidden="true" />
                  ) : null}
                </button>
              );
            })
          )}
        </div>
      </nav>
    </P.Sidebar>
  );
}
