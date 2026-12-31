import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { AppKindIcon } from "./GoatAppsIcons.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { CatalogEntry, InstalledGoatApp } from "./types.ts";

export function AppsCatalog({ installed }: { installed: ReadonlyMap<string, InstalledGoatApp> }) {
  const t = useWebT();
  const [busyAppId, setBusyAppId] = useState<string | null>(null);
  const install = async (entry: CatalogEntry) => {
    setBusyAppId(entry.id);
    await goatAppsStore.install({ repoUrl: entry.repoUrl, commitSha: entry.pinnedSha });
    setBusyAppId(null);
  };

  return (
    <section className="goat-apps-section" data-catalog-section="">
      <h2 className="goat-apps-section-title">{t("goatApps.catalog.heading")}</h2>
      <div className="goat-apps-catalog-grid">
        {OFFICIAL_APPS_CATALOG.map((entry) => (
          <article key={entry.id} className="goat-apps-catalog-card" data-catalog-app={entry.id}>
            <div className="goat-apps-catalog-card-head">
              <span className="goat-apps-card-icon">
                <AppKindIcon icon={entry.manifest.ui.icon} size={18} />
              </span>
              <div className="goat-apps-card-text">
                <span className="goat-apps-card-name">{entry.manifest.name}</span>
                <span className="goat-app-meta-quiet">{t("goatApps.catalog.badge.web")}</span>
              </div>
            </div>

            <p className="goat-apps-card-desc">{entry.manifest.description}</p>

            <div className="goat-apps-catalog-card-foot">
              <span className="goat-app-meta-quiet goat-app-mono">
                {`${entry.manifest.mcp.namespace} (${entry.manifest.mcp.tools.length})`}
              </span>
              {installed.has(entry.id) ? (
                <button type="button" className="goat-app-btn-secondary" data-catalog-open={entry.id}
                  onClick={() => goatAppsStore.openTab(entry.id)}>
                  {t("goatApps.actions.open")}
                </button>
              ) : (
                <button type="button" className="goat-app-btn-primary"
                  data-catalog-install={entry.id} disabled={busyAppId === entry.id}
                  onClick={() => void install(entry)}>
                  {t(busyAppId === entry.id ? "goatApps.import.installing" : "goatApps.actions.install")}
                </button>
              )}
            </div>
          </article>
        ))}
      </div>
    </section>
  );
}
