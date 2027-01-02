import { useRef, useState, type KeyboardEvent } from "react";
import { pickDesktopFolder, readGoat2DesktopBridge } from "../desktop/useDesktopBridges.ts";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { previewGitHubApp, previewLocalApp, resolveAppsHttpTransport, type LocalImportPreview } from "./appsApi.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { CloseGlyph, GitBranchIcon, ShieldCheckIcon } from "./GoatAppsIcons.tsx";
import { previewReleaseApp, type ReleasePreview } from "./releaseApi.ts";
import { needsUnsupported, isLevel2Runtime, isValidCommitSha, type GitHubImportPreview } from "./types.ts";
import { updateFromPreview } from "./updateApp.ts";
import "./releaseUpdates.css";

/** What the second field of each way to import asks for. */
const MODES = {
  github: { name: "goatApps.import.github", hint: "goatApps.import.subtitle", field: "goat-app-commit-sha", label: "goatApps.import.shaLabel", example: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678" },
  release: { name: "goatApps.import.release", hint: "goatApps.import.releaseSubtitle", field: "goat-app-release-tag", label: "goatApps.import.releaseLabel", example: "v1.2.3" },
  local_dir: { name: "goatApps.import.local", hint: "goatApps.import.localHint", field: "goat-app-folder", label: "goatApps.import.localPath", example: undefined },
} as const;
type ImportMode = keyof typeof MODES;
type Preview = GitHubImportPreview | ReleasePreview | LocalImportPreview;
interface ImportProps {
  readonly initialRepoUrl?: string | undefined;
  readonly initialCommitSha?: string | undefined;
  readonly initialMode?: ImportMode | undefined;
  readonly onClose: () => void;
  readonly onInstalled?: ((appId: string) => void) | undefined;
}

export function GitHubImportModal(props: ImportProps) {
  return <ImportForm key={JSON.stringify([props.initialRepoUrl, props.initialCommitSha, props.initialMode])} {...props} />;
}

function ImportForm(props: ImportProps) {
  const t = useWebT();
  const { mode, repoUrl, value, setValue, preview, previewing, sidecarConsent, error, hasNoPage, installing, shaValid,
    clearPreview, chooseFolder, fetchPreview, attachModalLifecycle, sidecarSpec, handleInstall,
    onInputKeyDown, changeMode, setRepoUrl, setSidecarConsent } = useImportSource(props);
  const local = mode === "local_dir", { hint, field, label, example } = MODES[mode];
  const isUpdate = preview !== null && "isInstalled" in preview && preview.isInstalled === true;
  return (
    <div className="goat-app-modal-backdrop" role="presentation" onClick={props.onClose}>
      <div
        ref={attachModalLifecycle}
        className="goat-app-modal"
        role="dialog"
        aria-modal="true"
        aria-label={t("goatApps.import.title")}
        data-github-import-modal=""
        onClick={(e) => e.stopPropagation()}
      >
        <header className="goat-app-modal-head">
          <div className="goat-app-panel-title-row">
            <GitBranchIcon size={15} />
            <h2 className="goat-app-modal-title">{t("goatApps.import.title")}</h2>
          </div>
          <button type="button" className="goat-app-icon-btn" aria-label={t("goatApps.actions.close")} onClick={props.onClose}>
            <CloseGlyph size={14} />
          </button>
        </header>

        <div className="goat-app-segment self-start" role="group" aria-label={t("goatApps.import.source")}>
          {(["github", "release", "local_dir"] as const).map(source => (
            <button
              key={source}
              type="button"
              data-import-mode={source}
              aria-pressed={mode === source}
              disabled={installing}
              className={mode === source ? "goat-app-segment-btn goat-app-segment-active" : "goat-app-segment-btn"}
              onClick={() => changeMode(source)}
            >
              {t(MODES[source].name)}
            </button>
          ))}
        </div>
        <p className="goat-app-panel-subtitle">{t(hint)}</p>

        {!local ? (
          <div className="goat-app-field">
            <label className="goat-app-label" htmlFor="goat-app-github-url">
              {t("goatApps.import.urlLabel")}
            </label>
            <input
              id="goat-app-github-url"
              data-import-url=""
              className="goat-app-input"
              type="url"
              disabled={installing}
              value={repoUrl}
              onChange={(e) => {
                clearPreview();
                setRepoUrl(e.target.value);
              }}
              onKeyDown={onInputKeyDown}
              placeholder={t("goatApps.import.urlPlaceholder")}
            />
          </div>
        ) : null}

        <div className="goat-app-field">
          <div className="goat-app-label-row">
            <label className="goat-app-label" htmlFor={field}>{t(label)}</label>
            {local && readGoat2DesktopBridge()?.pickFolder ? (
              <button type="button" className="goat-app-btn-secondary" disabled={installing} onClick={() => void chooseFolder()}>
                {t("goatApps.import.chooseFolder")}
              </button>
            ) : null}
            {mode === "github" ? (
              <span className={shaValid ? "goat-app-sha-ok" : "goat-app-meta-quiet"} data-sha-status={shaValid ? "valid" : "pending"}>
                {shaValid ? t("goatApps.import.shaPinned") : t("goatApps.import.shaHint")}
              </span>
            ) : null}
            {mode === "release" ? <span className="goat-app-meta-quiet">{t("goatApps.import.releaseHint")}</span> : null}
          </div>
          <div className="goat-app-sha-row">
            <input
              key={mode}
              id={field}
              data-import-folder={local ? "" : undefined}
              data-import-sha={mode === "github" ? "" : undefined}
              data-import-tag={mode === "release" ? "" : undefined}
              className="goat-app-input goat-app-mono"
              type="text"
              disabled={installing}
              value={value}
              onChange={(e) => {
                clearPreview();
                setValue(e.target.value);
              }}
              onKeyDown={onInputKeyDown}
              placeholder={example}
            />
            <button type="button" className="goat-app-btn-secondary" data-preview-import=""
              disabled={previewing || installing}
              onClick={() => void fetchPreview()}>
              {previewing ? t("goatApps.import.previewing") : t("goatApps.import.preview")}
            </button>
          </div>
        </div>

        {error ? (
          <div className="goat-app-inline-error" role="alert" data-import-error="">
            {error}
          </div>
        ) : null}
        {hasNoPage ? (
          <div className="goat-app-update-line" data-import-use-release="">
            <span>{t("goatApps.import.noPageHint")}</span>
            <button type="button" className="goat-app-btn-secondary" onClick={() => changeMode("release")}>{t("goatApps.import.useRelease")}</button>
          </div>
        ) : null}

        {preview && <ImportPreview preview={preview} sidecarConsent={sidecarConsent} setSidecarConsent={setSidecarConsent} installing={installing} />}

        <footer className="goat-app-modal-foot">
          <button type="button" className="goat-app-btn-secondary" onClick={props.onClose}>
            {t("goatApps.actions.cancel")}
          </button>
          <button type="button" className="goat-app-btn-primary" data-confirm-import=""
            disabled={installing || previewing || !preview || (mode === "github" && !shaValid) || (!!sidecarSpec && !sidecarConsent)}
            onClick={() => void handleInstall()}>
            {t(installing ? "goatApps.import.installing" : isUpdate ? "goatApps.actions.update" : mode === "github" ? "goatApps.import.install" : "goatApps.actions.install")}
          </button>
        </footer>
      </div>
    </div>
  );
}

function ImportPreview({ preview, sidecarConsent, setSidecarConsent, installing }: {
  preview: Preview;
  sidecarConsent: boolean; setSidecarConsent: (consent: boolean) => void; installing: boolean;
}) {
  const t = useWebT();
  const sidecarSpec = isLevel2Runtime(preview.manifest.runtime) ? preview.manifest.runtime.sidecar : null;
  const requestedPerms = ["storage", "composerChip", "localAgent", "bots", "externalAcp"] as const;
  const requested = [...requestedPerms.filter(key => preview.manifest.permissions[key]), preview.manifest.permissions.network ? "network" : "network:off"];
  return (
    <div className="goat-app-preview-box" data-import-preview="">
      <div className="goat-app-preview-head">
        <div>
          <div className="goat-app-preview-name">{preview.manifest.name}</div>
          <div className="goat-app-meta-quiet goat-app-mono">
            {preview.manifest.id} · {"assetSha256" in preview ? preview.tag : "path" in preview ? t("goatApps.import.local") : preview.commitSha.slice(0, 12)}
          </div>
        </div>
        <span className="goat-app-meta-quiet">
          {preview.manifest.level === 2 ? t("goatApps.level2Short") : t("goatApps.level1Short")}
        </span>
      </div>
      <p className="goat-app-preview-desc">{preview.manifest.description}</p>
      {"updateDiff" in preview && preview.updateDiff && preview.updateDiff.fromVersion !== preview.updateDiff.toVersion ? (
        <p className="goat-app-preview-desc" data-preview-replaces="">
          {t("goatApps.import.replaces", { from: preview.updateDiff.fromVersion, to: preview.updateDiff.toVersion })}
        </p>
      ) : null}
      {preview.manifest.remixOf ? (
        <p className="goat-app-meta-quiet goat-app-mono" data-remix-of="">
          {t("goatApps.remix.basedOn", {
            repo: preview.manifest.remixOf.repo,
            sha: preview.manifest.remixOf.commitSha.slice(0, 7),
          })}
        </p>
      ) : null}
      <dl className="goat-app-summary-grid">
        <div>
          <dt>{t("goatApps.import.slots")}</dt>
          <dd data-preview-slots="">{preview.manifest.ui?.slots.join(", ") || t("goatApps.headless")}</dd>
        </div>
        <div>
          <dt>{t("goatApps.import.namespace")}</dt>
          <dd className="goat-app-mono">{preview.manifest.mcp.namespace}</dd>
        </div>
        <div>
          <dt>{t("goatApps.import.capabilities")}</dt>
          <dd data-preview-permissions="">{requested.join(" · ")}</dd>
        </div>
        <div className="goat-app-import-wide">
          <dt>{t("goatApps.import.tools")}</dt>
          <dd className="goat-app-mono" data-preview-tools="">
            {preview.manifest.mcp.tools.length > 0
              ? preview.manifest.mcp.tools.map((tool) => tool.name).join(", ")
              : t("goatApps.import.noTools")}
          </dd>
        </div>
        {"assetSha256" in preview ? (
          <div className="goat-app-import-wide">
            <dt>{t("goatApps.import.releaseDigest")}</dt>
            <dd className="goat-app-mono" data-preview-digest="">{preview.assetSha256}</dd>
          </div>
        ) : null}
        {preview.bundleId ? (
          <div className="goat-app-import-wide">
            <dt>{t("goatApps.import.bundleId")}</dt>
            <dd className="goat-app-mono" data-preview-bundle-id="">
              {preview.bundleId}
            </dd>
          </div>
        ) : null}
      </dl>
      {needsUnsupported(preview.manifest) ? <p role="note" data-app-unsupported="">{t("goatApps.bridge.unsupported")}</p> : null}

      {sidecarSpec ? (
        <div className="goat-app-sidecar-consent" data-sidecar-consent-card="" role="region" aria-label={t("goatApps.import.sidecarTitle")}>
          <div className="goat-app-panel-title-row">
            <ShieldCheckIcon size={15} />
            <strong>{t("goatApps.import.sidecarTitle")}</strong>
          </div>
          <p className="goat-app-sidecar-copy">{t("goatApps.import.sidecarBody")}</p>
          <code className="goat-app-code-line">
            {t("goatApps.import.sidecarCommand", {
              command: `${sidecarSpec.command} ${sidecarSpec.args.join(" ")}`.trim(),
              idleSecs: sidecarSpec.idleTimeoutSecs,
            })}
          </code>
          <label className="goat-app-checkbox-row">
            <input type="checkbox" data-sidecar-consent-checkbox="" disabled={installing}
              checked={sidecarConsent}
              onChange={(e) => setSidecarConsent(e.target.checked)}/>
            <span>{t("goatApps.import.sidecarConfirm")}</span>
          </label>
        </div>
      ) : null}
    </div>
  );
}

function useImportSource(props: ImportProps) {
  const [owner] = useState(() => goatAppsStore.generation);
  const t = useWebT();
  const [mode, setMode] = useState<ImportMode>(props.initialMode ?? "github");
  const [repoUrl, setRepoUrl] = useState(props.initialRepoUrl ?? "");
  const [values, setValues] = useState({ github: props.initialCommitSha ?? "", release: "", local_dir: "" });
  const [preview, setPreview] = useState<Preview | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [sidecarConsent, setSidecarConsent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hasNoPage, setHasNoPage] = useState(false);
  const [installing, setInstalling] = useState(false);
  const previewAbortRef = useRef<AbortController | null>(null);
  const value = values[mode];
  const shaValid = isValidCommitSha(values.github);
  const setValue = (next: string) => setValues((before) => ({ ...before, [mode]: next }));

  const clearPreview = () => {
    previewAbortRef.current?.abort();
    previewAbortRef.current = null;
    setPreviewing(false);
    setPreview(null);
    setSidecarConsent(false);
    setError(null);
    setHasNoPage(false);
  };

  const changeMode = (next: ImportMode) => {
    if (mode === next) return;
    clearPreview();
    setMode(next);
  };

  const chooseFolder = async () => {
    clearPreview();
    const controller = new AbortController();
    previewAbortRef.current = controller;
    const folder = await pickDesktopFolder();
    if (!controller.signal.aborted && goatAppsStore.generation === owner && folder) setValue(folder);
  };

  const fetchPreview = useStableCallback(async () => {
    if (installing || previewing || goatAppsStore.generation !== owner) return;
    clearPreview();
    const controller = new AbortController();
    previewAbortRef.current = controller;
    setPreviewing(true);
    const options = { signal: controller.signal };
    const res = await (mode === "local_dir" ? previewLocalApp({ path: value }, options)
      : mode === "release" ? previewReleaseApp({ repoUrl, tag: value }, options) : previewGitHubApp({ repoUrl, commitSha: value }, options));
    if (controller.signal.aborted || goatAppsStore.generation !== owner) return;
    setPreviewing(false);
    if (!res.ok) {
      setError(res.code === "invalid_local_path" ? t("goatApps.import.localHint") : res.message);
      setHasNoPage(res.code === "app_page_missing");
    } else {
      setPreview(res.value);
    }
  });

  const attachModalLifecycle = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return;
    if (props.initialRepoUrl && props.initialCommitSha && shaValid) void fetchPreview();
    const unsubscribe = goatAppsStore.subscribe(() => {
      if (goatAppsStore.generation === owner) return;
      clearPreview();
      props.onClose();
      unsubscribe();
    });
    return () => {
      unsubscribe();
      previewAbortRef.current?.abort();
    };
  });

  const sidecarSpec = preview && isLevel2Runtime(preview.manifest.runtime) ? preview.manifest.runtime.sidecar : null;
  const handleInstall = async () => {
    if (installing || !preview || goatAppsStore.generation !== owner) return;
    if (sidecarSpec && !sidecarConsent) {
      setError(t("goatApps.import.sidecarConsentRequired"));
      return;
    }
    setInstalling(true);
    setError(null);
    const res = await takePreview(preview, !!sidecarSpec && sidecarConsent);
    if (goatAppsStore.generation !== owner || previewAbortRef.current?.signal.aborted) return;
    setInstalling(false);
    if (!res) return;
    if (!res.ok) {
      if (res.code === "bundle_changed" || res.code === "app_changed") {
        clearPreview();
        setError(t("goatApps.import.previewRequired"));
      } else setError(res.message);
      return;
    }
    props.onInstalled?.(res.value.manifest.id);
    props.onClose();
  };

  const onInputKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape") {
      event.preventDefault();
      props.onClose();
    } else if (event.key === "Enter") {
      event.preventDefault();
      void fetchPreview();
    }
  };

  return { mode, repoUrl, value, setValue, preview, previewing, sidecarConsent, error, hasNoPage, installing, shaValid,
    clearPreview, chooseFolder, fetchPreview, attachModalLifecycle, sidecarSpec, handleInstall,
    onInputKeyDown, changeMode, setRepoUrl, setSidecarConsent };
}

/** Installs what was previewed, or updates the app to it when it is installed from there. Null: the person did not want that after all. */
async function takePreview(preview: Preview, acceptSidecarConsent: boolean) {
  const { id } = preview.manifest, { generation } = goatAppsStore, transport = resolveAppsHttpTransport();
  const app = goatAppsStore.getSnapshot().installed.find((each) => each.manifest.id === id);
  // It was removed since the preview. Nobody agreed to install it anew.
  const isInstalled = "isInstalled" in preview && preview.isInstalled === true;
  if (isInstalled && !app) return { ok: false, code: "app_changed", message: "" } as const;
  const diff = "updateDiff" in preview ? preview.updateDiff : undefined;
  // An older host replaces the app of a folder without a word about it.
  const isReplaced = isInstalled || ("path" in preview && !preview.isNew && app?.source.kind === "local_dir");
  const take = async () => {
    // Also when another window removed it and this one did not hear of it: an update installs nothing anew.
    if (!isInstalled || !("assetSha256" in preview)) {
      return goatAppsStore.install({ ...preview, acceptSidecarConsent, ...(diff && { updateDiffId: diff.id }) }, transport, isReplaced);
    }
    const updated = await goatAppsStore.updateRelease(id, preview, transport);
    if (!updated.ok || !acceptSidecarConsent) return updated;
    if (generation !== goatAppsStore.generation) return null;
    return goatAppsStore.approveSidecarConsent(id, preview.bundleId, true, transport);
  };
  if (!app || !isReplaced) return take();
  // The person just allowed the program of this version, which then does not pause.
  const asked = diff && acceptSidecarConsent ? { ...diff, sidecarChanged: false, pausedGrants: diff.pausedGrants.filter((grant) => grant !== "sidecar") } : diff;
  return updateFromPreview(app, asked, take);
}
