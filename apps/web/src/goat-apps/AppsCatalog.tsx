import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { AppKindIcon } from "./GoatAppsIcons.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { CatalogEntry, InstalledGoatApp } from "./types.ts";
import { installFromCatalog, updateApp } from "./updateApp.ts";
import { offeredUpdate, useUpdateChecks } from "./updateChecks.ts";

function CatalogActions({ entry, app }: { readonly entry: CatalogEntry; readonly app: InstalledGoatApp | undefined }) {
  const t = useWebT();
  const [isInstalling, setIsInstalling] = useState(false);
  const checks = useUpdateChecks();
  const isUpdating = checks.updating.has(entry.id);
  if (!app) {
    const install = async () => {
      setIsInstalling(true);
      await installFromCatalog(entry);
      setIsInstalling(false);
    };
    return (
      <button type="button" className="goat-app-btn-primary" data-catalog-install={entry.id} disabled={isInstalling} onClick={() => void install()}>
        {t(isInstalling ? "goatApps.import.installing" : "goatApps.actions.install")}
      </button>
    );
  }
  const offer = offeredUpdate(app, checks);
  return (
    <div className="goat-apps-card-actions">
      <button type="button" className="goat-app-btn-secondary" data-catalog-open={entry.id} onClick={() => goatAppsStore.openTab(entry.id)}>
        {t("goatApps.actions.open")}
      </button>
      {offer ? (
        <button type="button" className="goat-app-btn-primary" data-catalog-update={entry.id} disabled={isUpdating} onClick={() => void updateApp(app, offer)}>
          {t(isUpdating ? "goatApps.update.updating" : "goatApps.actions.update")}
        </button>
      ) : null}
    </div>
  );
}

export function AppsCatalog({ installed }: { installed: ReadonlyMap<string, InstalledGoatApp> }) {
  const t = useWebT();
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
              <CatalogActions entry={entry} app={installed.get(entry.id)} />
            </div>
          </article>
        ))}
      </div>
    </section>
  );
}

