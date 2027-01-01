import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { useAppPages } from "./appPages.ts";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { AppKindIcon } from "./GoatAppsIcons.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { CatalogEntry, InstalledGoatApp } from "./types.ts";
import { updateApp } from "./updateApp.ts";

function CatalogActions({ entry, app }: { readonly entry: CatalogEntry; readonly app: InstalledGoatApp | undefined }) {
  const t = useWebT();
  const [isInstalling, setIsInstalling] = useState(false);
  const isUpdating = useAppPages((state) => (state.changing[entry.id] ?? 0) > 0);
  if (!app) {
    const install = async () => {
      setIsInstalling(true);
      await goatAppsStore.install({ repoUrl: entry.repoUrl, commitSha: entry.pinnedSha });
      setIsInstalling(false);
    };
    return (
      <button type="button" className="goat-app-btn-primary" data-catalog-install={entry.id} disabled={isInstalling} onClick={() => void install()}>
        {t(isInstalling ? "goatApps.import.installing" : "goatApps.actions.install")}
      </button>
    );
  }
  return (
    <div className="goat-apps-card-actions">
      <button type="button" className="goat-app-btn-secondary" data-catalog-open={entry.id} onClick={() => goatAppsStore.openTab(entry.id)}>
        {t("goatApps.actions.open")}
      </button>
      {isOffered(entry, app) ? (
        <button type="button" className="goat-app-btn-primary" data-catalog-update={entry.id} disabled={isUpdating} onClick={() => void updateApp(app, entry.pinnedSha)}>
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
/** Files that the person changed win over those of a new version, and a fork may not have its commit. */
const isOffered = ({ formerShas, repoUrl }: CatalogEntry, { source, remix }: InstalledGoatApp) =>
  formerShas.includes(source.commitSha ?? "") && source.repoUrl?.toLowerCase() === repoUrl.toLowerCase() && !remix?.modifiedFiles.length;

