// Opaque Recessed Precision Drawer for GitHub Publish (code/manifest only — zero user data per INV-02)
// and Local Overlay Remix diff & reset controls.
import { useState } from "react";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { CloseGlyph, GitBranchIcon, PublishUpIcon, ShieldCheckIcon } from "./GoatAppsIcons.tsx";
import type { InstalledGoatApp, PublishPrepareResult } from "./types.ts";

export function PublishRemixDrawer(props: {
  readonly app: InstalledGoatApp;
  readonly initialTab: "publish" | "remix";
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const [tab, setTab] = useState<"publish" | "remix">(props.initialTab);
  const [visibility, setVisibility] = useState<"private" | "public">("private");
  const [repoName, setRepoName] = useState(props.app.manifest.id);
  const [confirmCodeOnly, setConfirmCodeOnly] = useState(false);
  const [prepared, setPrepared] = useState<PublishPrepareResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handlePreparePublish = async () => {
    setError(null);
    setBusy(true);
    const res = await goatAppsStore.preparePublish({
      appId: props.app.manifest.id,
      visibility,
      repoName,
      confirmCodeOnly,
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.message);
      return;
    }
    setPrepared(res.value);
  };

  const handleRemixAction = async (action: "enable" | "reset") => {
    setError(null);
    setBusy(true);
    if (action === "reset" && !await confirmWithDialogFallback(t("goatApps.remix.confirmReset", { name: props.app.manifest.name }), {
      variant: "destructive", initialFocus: "cancel", labels: { confirm: t("goatApps.remix.resetAction") },
    })) return setBusy(false);
    const res = await goatAppsStore.toggleRemix(props.app.manifest.id, action);
    setBusy(false);
    if (!res.ok) setError(res.message);
  };

  return (
    <div className="goat-app-drawer-backdrop" role="presentation" onClick={props.onClose}>
      <aside
        className="goat-app-drawer"
        role="dialog"
        aria-modal="true"
        aria-label={tab === "publish" ? t("goatApps.publish.title") : t("goatApps.remix.title")}
        data-publish-remix-drawer={tab}
        onClick={(e) => e.stopPropagation()}
      >
        <header className="goat-app-modal-head">
          <div className="goat-app-panel-title-row">
            {tab === "publish" ? <PublishUpIcon size={15} /> : <GitBranchIcon size={15} />}
            <h2 className="goat-app-modal-title">
              {tab === "publish" ? t("goatApps.publish.title") : t("goatApps.remix.title")}
            </h2>
          </div>
          <button type="button" className="goat-app-icon-btn" aria-label={t("goatApps.actions.close")} onClick={props.onClose}>
            <CloseGlyph size={14} />
          </button>
        </header>

        <div className="goat-app-segment" role="tablist" aria-label={t("goatApps.publish.tabsAria")}>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "publish"}
            className={tab === "publish" ? "goat-app-segment-btn goat-app-segment-active" : "goat-app-segment-btn"}
            onClick={() => setTab("publish")}
          >
            {t("goatApps.publish.tab")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "remix"}
            className={tab === "remix" ? "goat-app-segment-btn goat-app-segment-active" : "goat-app-segment-btn"}
            onClick={() => setTab("remix")}
          >
            {t("goatApps.remix.tab")}
          </button>
        </div>

        {error ? (
          <div className="goat-app-inline-error" role="alert">
            {error}
          </div>
        ) : null}

        {tab === "publish" ? (
          <div className="goat-app-drawer-body" data-publish-pane="">
            <div className="goat-app-notice-box" data-inv02-notice="">
              <div className="goat-app-panel-title-row">
                <ShieldCheckIcon size={15} />
                <strong>{t("goatApps.publish.codeOnlyTitle")}</strong>
              </div>
              <p className="goat-app-sidecar-copy">{t("goatApps.publish.codeOnlyBody")}</p>
            </div>

            <div className="goat-app-field">
              <label className="goat-app-label" htmlFor="goat-app-publish-repo">
                {t("goatApps.publish.repoLabel")}
              </label>
              <input
                id="goat-app-publish-repo"
                className="goat-app-input goat-app-mono"
                value={repoName}
                onChange={(e) => setRepoName(e.target.value)}
              />
            </div>

            <div className="goat-app-field">
              <span className="goat-app-label">{t("goatApps.publish.visibilityLabel")}</span>
              <div className="goat-app-segment" role="radiogroup" aria-label={t("goatApps.publish.visibilityLabel")}>
                <button
                  type="button"
                  role="radio"
                  aria-checked={visibility === "private"}
                  className={visibility === "private" ? "goat-app-segment-btn goat-app-segment-active" : "goat-app-segment-btn"}
                  onClick={() => setVisibility("private")}
                >
                  {t("goatApps.publish.private")}
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={visibility === "public"}
                  className={visibility === "public" ? "goat-app-segment-btn goat-app-segment-active" : "goat-app-segment-btn"}
                  onClick={() => setVisibility("public")}
                >
                  {t("goatApps.publish.public")}
                </button>
              </div>
            </div>

            <label className="goat-app-checkbox-row">
              <input
                type="checkbox"
                data-publish-code-only-checkbox=""
                checked={confirmCodeOnly}
                onChange={(e) => setConfirmCodeOnly(e.target.checked)}
              />
              <span>{t("goatApps.publish.confirmCodeOnly")}</span>
            </label>

            <button
              type="button"
              className="goat-app-btn-primary"
              data-prepare-publish=""
              disabled={busy || !confirmCodeOnly}
              onClick={() => void handlePreparePublish()}
            >
              {busy ? t("goatApps.publish.preparing") : t("goatApps.publish.prepareAction")}
            </button>

            {prepared ? (
              <div className="goat-app-preview-box" data-publish-prepared="">
                <div className="goat-app-preview-name">
                  {t("goatApps.publish.readyTitle", { repo: prepared.repoName, visibility: prepared.visibility })}
                </div>
                <p className="goat-app-meta-quiet">{prepared.commitMessage}</p>
                <ul className="goat-app-file-list">
                  {prepared.files.map((file) => (
                    <li key={file} className="goat-app-mono">
                      {file}
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </div>
        ) : (
          <RemixPane app={props.app} busy={busy} handleRemixAction={handleRemixAction} />
        )}
      </aside>
    </div>
  );
}

function RemixPane({ app, busy, handleRemixAction }: {
  app: InstalledGoatApp; busy: boolean; handleRemixAction: (action: "enable" | "reset") => Promise<void>;
}) {
  const t = useWebT();
  return (
    <div className="goat-app-drawer-body" data-remix-pane="">
      <p className="goat-app-panel-subtitle">{t("goatApps.remix.subtitle")}</p>
      <p className="goat-app-meta-quiet" data-remix-empty-data-note="">
        {t("goatApps.remix.emptyDataNote")}
      </p>
      {app.manifest.remixOf ? (
        <p className="goat-app-meta-quiet goat-app-mono" data-remix-of="">
          {t("goatApps.remix.basedOn", {
            repo: app.manifest.remixOf.repo,
            sha: app.manifest.remixOf.commitSha.slice(0, 7),
          })}
        </p>
      ) : null}
      <div className="goat-app-preview-box">
        <div className="goat-app-preview-head">
          <span className="goat-app-preview-name">
            {app.remix?.active ? t("goatApps.remix.activeStatus") : app.source.commitSha ? t("goatApps.remix.pinnedStatus") : app.manifest.name}
          </span>
          <span className="goat-app-meta-quiet goat-app-mono">
            {app.source.commitSha?.slice(0, 12) ?? t("goatApps.import.local")}
          </span>
        </div>
        {app.remix?.active ? (
          <>
            <ul className="goat-app-file-list">
              {app.remix.modifiedFiles.map((file) => (
                <li key={file} className="goat-app-mono">
                  {file}
                </li>
              ))}
            </ul>
            <pre className="goat-app-diff-well" data-remix-diff="">
              {app.remix.diffSummary}
            </pre>
            <button
              type="button"
              className="goat-app-btn-secondary"
              data-reset-remix=""
              disabled={busy}
              onClick={() => void handleRemixAction("reset")}
            >
              {t("goatApps.remix.resetAction")}
            </button>
          </>
        ) : (
          <button
            type="button"
            className="goat-app-btn-primary"
            data-enable-remix=""
            disabled={busy}
            onClick={() => void handleRemixAction("enable")}
          >
            {t("goatApps.remix.enableAction")}
          </button>
        )}
      </div>
    </div>
  );
}
