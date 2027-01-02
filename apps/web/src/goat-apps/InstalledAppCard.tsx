import type { KeyboardEvent } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { AppPermissionsPanel } from "./AppPermissionsPanel.tsx";
import { AppUpdateLine, CheckForUpdatesButton } from "./AppUpdateLine.tsx";
import { SidebarPin } from "./appPins.tsx";
import { AppKindIcon, DockPanelIcon, FullTabIcon, GitBranchIcon, PublishUpIcon, ShieldCheckIcon } from "./GoatAppsIcons.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { grantNames } from "./grantNames.ts";
import { isValidCommitSha, type InstalledGoatApp } from "./types.ts";

export interface InstalledAppCardProps {
  readonly app: InstalledGoatApp;
  readonly busy: boolean;
  readonly showingPerms: boolean;
  /** The commit SHA being typed for this app; null while its editor is closed. */
  readonly shaValue: string | null;
  readonly onShaEdit: (value: string | null) => void;
  readonly onShaCommit: () => void;
  /** Lets the person choose another release of the app's repository. */
  readonly onChooseRelease: () => void;
  readonly onTogglePermissions: () => void;
  readonly onOpenDrawer: (tab: "publish" | "remix") => void;
  readonly onOpenInDock: () => void;
  readonly onUninstall: () => void;
}

export function InstalledAppCard(props: InstalledAppCardProps) {
  const { app, busy, showingPerms, shaValue, onShaEdit, onShaCommit, onTogglePermissions, onOpenDrawer, onOpenInDock, onUninstall } = props;
  const t = useWebT();
  const pending = app.notGranted ?? [];
  const onShaKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape") {
      event.preventDefault();
      onShaEdit(null);
    } else if (event.key === "Enter") {
      event.preventDefault();
      onShaCommit();
    }
  };
  return (
    <article className="goat-apps-installed-card" data-installed-app={app.manifest.id}>
      <div className="goat-apps-card-top">
        <div className="goat-apps-card-ident">
          <span className="goat-apps-card-icon">
            <AppKindIcon icon={app.manifest.ui?.icon ?? "apps"} size={18} />
          </span>
          <div className="goat-apps-card-text">
            <div className="goat-apps-card-name-row">
              <span className="goat-apps-card-name">{app.manifest.name}</span>
              <span className="goat-app-meta-quiet">
                {!app.manifest.ui ? t("goatApps.headless") : app.manifest.level === 2 ? t("goatApps.level2Short") : t("goatApps.level1Short")}
              </span>
              {app.remix?.active ? (
                <span className="goat-app-signal-tag" data-remix-badge="">
                  {t("goatApps.remix.badge")}
                </span>
              ) : null}
            </div>
            <p className="goat-apps-card-desc">{app.manifest.description}</p>
            <div className="goat-apps-card-meta-line">
              <span className="goat-app-mono">{app.manifest.mcp.namespace}</span>
              <span>·</span>
              <span className="goat-app-mono">
                {app.source.releaseTag ? t("goatApps.installed.releaseTag", { tag: app.source.releaseTag })
                  : app.source.commitSha ? t("goatApps.installed.shaTag", { sha: app.source.commitSha.slice(0, 10) }) : t("goatApps.import.local")}
              </span>
              {app.manifest.remixOf ? (
                <>
                  <span>·</span>
                  <span className="goat-app-mono" data-remix-of="">
                    {t("goatApps.remix.basedOn", {
                      repo: app.manifest.remixOf.repo,
                      sha: app.manifest.remixOf.commitSha.slice(0, 7),
                    })}
                  </span>
                </>
              ) : null}
            </div>
            {pending.length > 0 && (
              <div className="goat-app-inline-error" role="status" data-reconsent-notice="">
                {t("goatApps.update.reconsentNotice", { permissions: grantNames(t, pending) })}
              </div>
            )}
            <AppUpdateLine app={app} />
          </div>
        </div>

        {app.manifest.ui && <div className="goat-apps-card-actions">
          <button type="button" className="goat-app-btn-primary"
            data-open-fulltab={app.manifest.id}
            onClick={() => goatAppsStore.openTab(app.manifest.id)}>
            <FullTabIcon size={13} />
            <span>{t("goatApps.actions.openFullTab")}</span>
          </button>
          <button type="button" className="goat-app-btn-secondary"
            data-open-dock={app.manifest.id}
            onClick={onOpenInDock}>
            <DockPanelIcon size={13} />
            <span>{t("goatApps.actions.openInDock")}</span>
          </button>
        </div>}
      </div>

      <div className="goat-apps-card-footer">
        <SidebarPin app={app} />
        <button type="button" className="goat-app-btn-quiet"
          data-toggle-permissions={app.manifest.id}
          onClick={onTogglePermissions}>
          <ShieldCheckIcon size={13} />
          <span>{t("goatApps.permissions.title")}</span>
        </button>
        <button type="button" className="goat-app-btn-quiet"
          data-open-remix={app.manifest.id}
          onClick={() => onOpenDrawer("remix")}>
          <GitBranchIcon size={13} />
          <span>{t("goatApps.remix.tab")}</span>
        </button>
        <button type="button" className="goat-app-btn-quiet"
          data-open-publish={app.manifest.id}
          onClick={() => onOpenDrawer("publish")}>
          <PublishUpIcon size={13} />
          <span>{t("goatApps.publish.tab")}</span>
        </button>
        <CheckForUpdatesButton app={app} />
        {app.source.releaseTag ? (
          <button type="button" className="goat-app-btn-quiet" data-choose-release={app.manifest.id} onClick={props.onChooseRelease}>
            <span>{t("goatApps.actions.chooseRelease")}</span>
          </button>
        ) : null}
        {app.source.commitSha && <button
          type="button"
          className="goat-app-btn-quiet"
          data-open-update-sha={app.manifest.id}
          onClick={() => onShaEdit(shaValue === null ? (app.source.commitSha ?? "") : null)}
        >
          <span>{t("goatApps.actions.updateSha")}</span>
        </button>}
        <span className="goat-app-spacer" />
        <button
          type="button"
          className="goat-app-btn-quiet goat-app-btn-danger"
          data-uninstall-app={app.manifest.id}
          disabled={busy}
          onClick={onUninstall}
        >
          <span>{t("goatApps.actions.uninstall")}</span>
        </button>
      </div>

      {shaValue !== null ? (
        <div className="goat-apps-sha-inline" data-sha-editor={app.manifest.id}>
          <input className="goat-app-input goat-app-mono" maxLength={40}
            value={shaValue} aria-label={t("goatApps.import.shaLabel")}
            onChange={(e) => onShaEdit(e.target.value)}
            onKeyDown={onShaKeyDown}/>
          <button type="button" className="goat-app-btn-primary"
            disabled={!isValidCommitSha(shaValue) || busy}
            onClick={onShaCommit}>
            {t("goatApps.actions.saveSha")}
          </button>
        </div>
      ) : null}

      {showingPerms ? (
        <div className="goat-apps-card-perms">
          <AppPermissionsPanel app={app} />
        </div>
      ) : null}
    </article>
  );
}
