import { useState, type ReactNode } from "react";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import * as P from "../paper/parts.tsx";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { AppPermissionsPanel } from "./AppPermissionsPanel.tsx";
import { APPS_PAGE } from "./appPages.ts";
import { CheckAllForUpdates } from "./AppUpdateLine.tsx";
import { AppsCatalog } from "./AppsCatalog.tsx";
import { GitHubImportModal } from "./GitHubImportModal.tsx";
import { GoatAppFrame } from "./GoatAppFrame.tsx";
import { GitBranchIcon } from "./GoatAppsIcons.tsx";
import { GoatAppsSidebar } from "./GoatAppsSidebar.tsx";
import { goatAppsStore, useGoatAppsState } from "./GoatAppsStore.ts";
import { GoatAppsTabBar } from "./GoatAppsTabBar.tsx";
import { InstalledAppCard } from "./InstalledAppCard.tsx";
import { updateApp } from "./updateApp.ts";
import { ensureUpdatesChecked } from "./updateChecks.ts";
import { openGoatAppInRightPanel } from "./navigation.ts";
import { PublishRemixDrawer } from "./PublishRemixDrawer.tsx";
import { isValidCommitSha, type InstalledGoatApp } from "./types.ts";
import "./goatApps.css";

export interface GoatAppsModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly wrapSidebar: ((content: ReactNode) => ReactNode) | null;
  readonly activeThreadId: string | null;
  readonly setUi: (patch: Partial<UiState>) => void;
}

export function GoatAppsMode(props: GoatAppsModeProps) {
  const t = useWebT();
  const snap = useGoatAppsState();

  goatAppsStore.ensureLoaded();
  ensureUpdatesChecked();

  const [importSeed, setImportSeed] = useState<{
    readonly repoUrl?: string;
    readonly commitSha?: string;
    readonly mode?: "release";
  } | null>(null);
  const [permissionsAppId, setPermissionsAppId] = useState<string | null>(null);
  const [drawerState, setDrawerState] = useState<{
    readonly appId: string;
    readonly tab: "publish" | "remix";
  } | null>(null);
  const [shaEdit, setShaEdit] = useState<{ readonly appId: string; readonly value: string } | null>(null);
  const [busyAppId, setBusyAppId] = useState<string | null>(null);

  const installedById = new Map(snap.installed.map((item) => [item.manifest.id, item]));
  const activeTabApp = snap.activeTabId ? installedById.get(snap.activeTabId) : undefined;
  const permissionsApp = permissionsAppId ? (installedById.get(permissionsAppId) ?? null) : null;
  const drawerApp = drawerState ? (installedById.get(drawerState.appId) ?? null) : null;

  const openInRightDock = (app: InstalledGoatApp) => {
    openGoatAppInRightPanel(props.activeThreadId, { appId: app.manifest.id, title: app.manifest.name });
    props.setUi({ mode: "threads" });
  };

  const handleShaCommit = async () => {
    const app = shaEdit && installedById.get(shaEdit.appId);
    if (!app || !isValidCommitSha(shaEdit.value)) return;
    setBusyAppId(shaEdit.appId);
    const res = await updateApp(app, { kind: "commit_sha", commitSha: shaEdit.value });
    setBusyAppId(null);
    if (res?.ok) setShaEdit(null);
  };

  const uninstall = async (app: InstalledGoatApp) => {
    const { id, name } = app.manifest;
    setBusyAppId(id);
    const sure = await confirmWithDialogFallback(t("goatApps.uninstall.confirm", { name }), {
      variant: "destructive", initialFocus: "cancel", labels: { confirm: t("goatApps.actions.uninstall") },
    });
    if (sure) await goatAppsStore.uninstall(id);
    setBusyAppId(null);
  };

  const metrics = [
    ["installed", snap.installed.length],
    ["mcpTools", snap.installed.reduce((sum, app) => sum + app.manifest.mcp.tools.length, 0)],
  ] as const;

  const sidebarContent = (
    <GoatAppsSidebar installed={snap.installed} activeTabId={snap.activeTabId}
      onImport={() => setImportSeed({})} />
  );

  const main = (
    <main className="goat-apps-well" data-goat-apps-mode="" aria-label={t("goatApps.nav")}>
      <GoatAppsTabBar
        openTabIds={snap.openTabIds}
        activeTabId={snap.activeTabId}
        installedById={installedById}
        onOpenPermissions={(app, mode = "toggle") =>
          setPermissionsAppId((prev) => (mode === "open" ? app.manifest.id : prev === app.manifest.id ? null : app.manifest.id))
        }
        onOpenInRightDock={openInRightDock}
      />

      {activeTabApp ? (
        <div className="goat-apps-fulltab-stage" data-fulltab-stage={activeTabApp.manifest.id}>
          <GoatAppFrame
            key={activeTabApp.manifest.id}
            app={activeTabApp}
            place={APPS_PAGE}
            slot="tab"
            visible
            noPage={(
              <div className="goat-app-dock-empty">
                <p className="goat-app-dock-empty-title">{activeTabApp.manifest.name}</p>
                <p className="goat-app-dock-empty-body">{t("goatApps.headless")}</p>
              </div>
            )}
          />
          {permissionsApp && permissionsApp.manifest.id === activeTabApp.manifest.id ? (
            <div className="goat-apps-inline-side">
              <AppPermissionsPanel app={permissionsApp} onClose={() => setPermissionsAppId(null)}/>
            </div>
          ) : null}
        </div>
      ) : (
        <div className="goat-apps-hub-scroll">
          <div className="goat-apps-hub-container">
            <header className="goat-apps-hub-head">
              <div>
                <h1 className="goat-apps-hub-title">{t("goatApps.hub.title")}</h1>
                <p className="goat-apps-hub-subtitle">{t("goatApps.hub.subtitle")}</p>
              </div>
              <div className="goat-apps-hub-head-actions">
                <CheckAllForUpdates apps={snap.installed} />
                <button type="button" className="goat-app-btn-primary" data-open-github-import-main=""
                  onClick={() => setImportSeed({})}>
                  <GitBranchIcon size={14} />
                  <span>{t("goatApps.actions.importGitHub")}</span>
                </button>
              </div>
            </header>

            <section className="goat-apps-metrics" aria-label={t("goatApps.metrics.aria")}>
              {metrics.map(([label, value]) => (
                <div key={label} className="goat-apps-metric-card">
                  <span className="goat-apps-metric-value">{value}</span>
                  <span className="goat-apps-metric-label">{t(`goatApps.metrics.${label}`)}</span>
                </div>
              ))}
            </section>

            {snap.error ? (
              <div className="goat-app-inline-error" role="alert">
                {snap.error}
              </div>
            ) : null}

            {snap.installed.length > 0 ? (
              <section className="goat-apps-section" data-installed-section="">
                <h2 className="goat-apps-section-title">{t("goatApps.installed.heading")}</h2>
                <div className="goat-apps-installed-list">
                  {snap.installed.map((app) => {
                    const appId = app.manifest.id;
                    const showingPerms = permissionsAppId === appId;
                    return (
                      <InstalledAppCard key={appId} app={app} busy={busyAppId === appId} showingPerms={showingPerms}
                        shaValue={shaEdit?.appId === appId ? shaEdit.value : null}
                        onShaEdit={(value) => setShaEdit(value === null ? null : { appId, value })}
                        onShaCommit={() => void handleShaCommit()}
                        onChooseRelease={() => setImportSeed({ repoUrl: app.source.repoUrl ?? "", mode: "release" })}
                        onTogglePermissions={() => setPermissionsAppId(showingPerms ? null : appId)}
                        onOpenDrawer={(tab) => setDrawerState({ appId, tab })}
                        onOpenInDock={() => openInRightDock(app)}
                        onUninstall={() => void uninstall(app)} />
                    );
                  })}
                </div>
              </section>
            ) : null}

            <AppsCatalog installed={installedById} />
          </div>
        </div>
      )}

      {importSeed !== null ? (
        <GitHubImportModal initialRepoUrl={importSeed.repoUrl}
          initialCommitSha={importSeed.commitSha} initialMode={importSeed.mode} onClose={() => setImportSeed(null)}/>
      ) : null}

      {drawerApp && drawerState ? (
        <PublishRemixDrawer app={drawerApp} initialTab={drawerState.tab}
          onClose={() => setDrawerState(null)}/>
      ) : null}
    </main>
  );

  return (
    <P.Frame
      top={props.top}
      rail={props.rail}
      sidebar={props.wrapSidebar ? props.wrapSidebar(sidebarContent) : null}
      main={main}
    />
  );
}
