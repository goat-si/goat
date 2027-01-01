// Right Dock App Surface mounted inside V1ThreadRightPanel (`kind === "goat-app"`).
// Hosts any installed Level 1 or Level 2 app with live selection chip binding into the active thread composer.
import { useState } from "react";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import { composerDraftKeyForThread } from "../composer/composerDraftStore.ts";
import { AppPermissionsPanel } from "./AppPermissionsPanel.tsx";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { GoatAppFrame } from "./GoatAppFrame.tsx";
import { goatAppsStore, useGoatAppsState } from "./GoatAppsStore.ts";
import { openGoatAppsHub } from "./navigation.ts";
import "./goatApps.css";

export function GoatAppDockSurface(props: {
  readonly appId: string;
  readonly title: string;
  readonly threadId: string | null;
}) {
  const t = useWebT();
  const snap = useGoatAppsState();
  const [showPermissions, setShowPermissions] = useState(false);

  goatAppsStore.ensureLoaded();

  const installedApp = snap.installed.find((entry) => entry.manifest.id === props.appId) ?? null;
  const catalogFallback = !installedApp ? (OFFICIAL_APPS_CATALOG.find((entry) => entry.id === props.appId) ?? null) : null;
  const targetDraftKey = composerDraftKeyForThread(props.threadId);

  const noPage = (
    <div className="goat-app-dock-empty" data-right-panel="goat-app" data-goat-app-missing={props.appId}>
      <p className="goat-app-dock-empty-title">{props.title}</p>
      <p className="goat-app-dock-empty-body">{installedApp ? t("goatApps.headless") : t("goatApps.dock.notInstalled")}</p>
      <div className="goat-app-dock-empty-actions">
        {catalogFallback ? (
          <button
            type="button"
            className="goat-app-btn-primary"
            onClick={() => {
              void goatAppsStore.install({
                repoUrl: catalogFallback.repoUrl,
                commitSha: catalogFallback.pinnedSha,
              });
            }}
          >
            {t("goatApps.actions.install")}
          </button>
        ) : null}
        <button
          type="button"
          className="goat-app-btn-secondary"
          onClick={() => openGoatAppsHub(props.appId)}
        >
          {t("goatApps.actions.openHub")}
        </button>
      </div>
    </div>
  );
  if (!installedApp) return noPage;

  return (
    <div className="goat-app-dock-root" data-right-panel="goat-app" data-goat-app-dock={props.appId}>
      <GoatAppFrame
        key={installedApp.manifest.id}
        app={installedApp}
        slot="right_dock"
        noPage={noPage}
        targetDraftKey={targetDraftKey}
        onOpenPermissions={() => setShowPermissions((prev) => !prev)}
        onOpenFullTab={() => {
          goatAppsStore.openTab(installedApp.manifest.id);
          openGoatAppsHub(installedApp.manifest.id);
        }}
      />
      {showPermissions ? (
        <div className="goat-app-dock-drawer" data-dock-permissions="">
          <AppPermissionsPanel
            app={installedApp}
            onClose={() => setShowPermissions(false)}
          />
        </div>
      ) : null}
    </div>
  );
}
