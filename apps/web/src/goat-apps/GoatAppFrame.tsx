import { useRef, useState } from "react";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY, scheduleDoubleRafReveal } from "@goat2/client";
import type { ArtifactRender } from "@goat2/contracts-rs";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
import { artifactRenderShell } from "../artifacts/api.ts";
import {
  ARTIFACT_SHELL_PATH,
  attachHostedDocument,
  HOSTED_DOCUMENT_LOADS,
  readHostedRender,
  resolveRenderUrl,
} from "../artifacts/ArtifactFrame.tsx";
import { hostedHttp, isHostedWeb } from "../hosted/hostedHttp.ts";
import { attachGoatAppBridge } from "./appBridge.ts";
import { closeGoatAppRender, getGoatApp, openGoatAppRender, resolveAppsHttpTransport, submitAppToolResult } from "./appsApi.ts";
import { attachSidebarDocument } from "./sidebarFrame.ts";
import { sidebarDeclaration } from "./sidebarItems.ts";
import { attachAppComposerChip } from "./composerAppChips.ts";
import { goatAppsStore, useGoatAppSelectionChip } from "./GoatAppsStore.ts";
import { AppKindIcon, DockPanelIcon, FullTabIcon, RefreshGlyph, ShieldCheckIcon } from "./GoatAppsIcons.tsx";
import { type AppOpenRender, type ComposerAppChip, type InstalledGoatApp } from "./types.ts";

export interface GoatAppFrameProps {
  readonly app: InstalledGoatApp;
  readonly slot: "right_dock" | "tab";
  readonly targetDraftKey?: string | null | undefined;
  readonly onOpenPermissions?: (() => void) | undefined;
  readonly onOpenInRightDock?: (() => void) | undefined;
  readonly onOpenFullTab?: (() => void) | undefined;
  readonly onChipAttached?: ((chip: ComposerAppChip) => void) | undefined;
}

/** The addresses that a page may reach for as long as it is loaded. */
const reachOf = ({ manifest, permissions: { network } }: InstalledGoatApp) => JSON.stringify(network && manifest.network?.allowlist);

/** The version and the rights that a page was loaded with. The host ends the page when one of them changes. */
const pageKey = (app: InstalledGoatApp) => JSON.stringify([app.manifest.id, app.bundleId, app.source.commitSha,
  app.permissions.storage, app.permissions.composerChip, reachOf(app), app.sidecarConsentAccepted]);

export function GoatAppFrame(props: GoatAppFrameProps) {
  const { app, slot } = props;
  const [page, setPage] = useState(app);
  const changed = pageKey(page) !== pageKey(app);
  // Someone else's change leaves the page and what was typed there on screen. A page that lost an address goes at once.
  const reload = changed && (goatAppsStore.isAgreed(app) || page.manifest.id !== app.manifest.id || reachOf(page) !== reachOf(app));
  if (reload) setPage(app);
  if (!app.manifest.ui) return null;
  return <AppSession key={pageKey(page) + slot} {...props} app={changed && !reload ? page : app}
    onLoadChanged={changed && !reload ? () => setPage(app) : undefined} />;
}

function AppSession(props: GoatAppFrameProps & { readonly onLoadChanged: (() => void) | undefined }) {
  const { app, slot } = props;
  const t = useWebT();
  const appId = app.manifest.id;
  const { activeSelection, reloadNonce, setReloadNonce, shown, openError,
    openRender, resolvedRenderSrc, attachSession, attachFrame } = useAppRender(props);
  return (
    <section
      className="goat-app-surface"
      data-goat-app-surface={appId}
      data-goat-app-slot={slot}
      aria-label={app.manifest.name}
    >
      <header className="goat-app-surface-bar">
        <div className="goat-app-surface-identity">
          <span className="goat-app-icon-slot">
            <AppKindIcon icon={app.manifest.ui?.icon ?? "apps"} size={15} />
          </span>
          <span className="goat-app-surface-name">{app.manifest.name}</span>
          <span className="goat-app-meta-quiet">
            {app.manifest.level === 2 ? t("goatApps.level2Short") : t("goatApps.level1Short")}
          </span>
          {app.remix?.active ? (
            <span className="goat-app-signal-tag" data-remix-badge="">
              {t("goatApps.remix.badge")}
            </span>
          ) : null}
        </div>

        <div className="goat-app-surface-signals">
          {activeSelection ? (
            <span className="goat-app-chip-badge" data-live-selection-chip="">
              {t("goatApps.frame.chipAttached", { label: activeSelection.label })}
            </span>
          ) : null}
        </div>

        <div className="goat-app-surface-actions">
          {props.onOpenPermissions ? (
            <button type="button" className="goat-app-icon-btn"
              aria-label={t("goatApps.permissions.title")}
              onClick={props.onOpenPermissions}>
              <ShieldCheckIcon size={14} />
            </button>
          ) : null}
          {slot === "tab" && props.onOpenInRightDock ? (
            <button type="button" className="goat-app-icon-btn"
              aria-label={t("goatApps.actions.openInDock")}
              onClick={props.onOpenInRightDock}>
              <DockPanelIcon size={14} />
            </button>
          ) : null}
          {slot === "right_dock" && props.onOpenFullTab ? (
            <button type="button" className="goat-app-icon-btn"
              aria-label={t("goatApps.actions.openFullTab")}
              onClick={props.onOpenFullTab}>
              <FullTabIcon size={14} />
            </button>
          ) : null}
          <button
            type="button"
            className="goat-app-icon-btn"
            aria-label={t("goatApps.actions.reload")}
            onClick={() => {
              void goatAppsStore.refreshApp(appId);
              setReloadNonce((n) => n + 1);
            }}
          >
            <RefreshGlyph size={14} />
          </button>
        </div>
      </header>

      {props.onLoadChanged ? (
        <div className="goat-app-inline-error" role="alert" data-goat-app-changed="">
          <span>{t("goatApps.frame.changed", { name: app.manifest.name })}</span>{" "}
          <button type="button" className="goat-app-btn-secondary" onClick={props.onLoadChanged}>{t("goatApps.actions.reload")}</button>
        </div>
      ) : null}

      <div key={`${appId}:session:${reloadNonce}`} ref={attachSession} className="goat-app-frame-host">
        {openError ? (
          <div className="goat-app-dock-empty" role="alert" data-goat-app-open-error="">
            <p className="goat-app-dock-empty-title">{app.manifest.name}</p>
            <p className="goat-app-dock-empty-body">{openError}</p>
            <div className="goat-app-dock-empty-actions">
              <button type="button" className="goat-app-btn-secondary"
                onClick={() => setReloadNonce((n) => n + 1)}>
                {t("goatApps.actions.reload")}
              </button>
            </div>
          </div>
        ) : openRender && resolvedRenderSrc ? (
          <iframe key={`${appId}:${openRender.frameGeneration}:${reloadNonce}`} ref={attachFrame}
            className="goat-app-iframe" data-goat-app-frame={appId}
            data-frame-generation={openRender.frameGeneration} data-shown={shown ? "true" : "false"}
            title={app.manifest.name}
            sandbox={app.permissions.network ? "allow-scripts allow-forms" : "allow-scripts"}
            allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY} referrerPolicy="no-referrer" src={resolvedRenderSrc}/>
        ) : null}
      </div>
    </section>
  );
}

function useAppRender(props: GoatAppFrameProps) {
  const { app, slot } = props;
  // The panel keeps the frame when another thread comes on screen.
  const targetDraftKey = useLatestRef(props.targetDraftKey);
  const t = useWebT();
  const appId = app.manifest.id;
  const activeSelection = useGoatAppSelectionChip(appId);
  const [reloadNonce, setReloadNonce] = useState(0);
  /** The page's number on the host, which changes when its session is renewed. */
  const generation = useRef<number | null>(null);
  const [shown, setShown] = useState(false);
  const [openRender, setOpenRender] = useState<AppOpenRender | null>(null);
  const [openError, setOpenError] = useState<string | null>(null);

  const transport = resolveAppsHttpTransport();
  const hosted = isHostedWeb() ? hostedHttp() : null;
  const inject = sidebarDeclaration(app) !== null;
  const resolvedRenderSrc =
    openRender === null
      ? null
      : hosted || inject
        ? ARTIFACT_SHELL_PATH
        : resolveRenderUrl(openRender.renderUrl, transport?.base ?? null);

  // React 19 ref cleanup with stable callback identity: runs once per session key (never re-runs on state updates).
  const attachSession = useStableCallback((container: HTMLDivElement | null) => {
    if (!container) return undefined;
    const controller = new AbortController();
    generation.current = null;
    setOpenError(null);
    setOpenRender(null);
    setShown(false);
    void openGoatAppRender(appId, artifactRenderShell(), { transport, signal: controller.signal }).then((res) => {
      if (controller.signal.aborted) return;
      if (!res.ok) {
        setOpenError(res.message);
        return;
      }
      generation.current = res.value.frameGeneration;
      setOpenRender(res.value);
    });
    return () => {
      controller.abort();
      if (generation.current !== null) void closeGoatAppRender(appId, generation.current, transport);
    };
  });

  // React 19 ref cleanup with stable callback identity: binds bridge v2 + live `/api/artifacts/storage/events` long-poll once per iframe key.
  const attachFrame = useStableCallback((iframe: HTMLIFrameElement | null) => {
    if (!iframe || !openRender) return undefined;
    const currentTransport = resolveAppsHttpTransport();
    const currentHosted = isHostedWeb() ? hostedHttp() : null;
    const targetLoads = currentHosted || inject ? HOSTED_DOCUMENT_LOADS : 1;
    const composerChipAllowed =
      (openRender.composerChip ?? openRender.capabilities.composerChip ?? app.permissions.composerChip) === true;
    const toolsAllowed = openRender.tools === true;
    const storageAllowed = (openRender.capabilities.storage ?? app.permissions.storage) === true;

    let cancelReveal: (() => void) | null = null;
    const detachBridge = attachGoatAppBridge(iframe, {
      appId,
      storageAllowed,
      composerChipAllowed,
      toolsAllowed,
      base: currentTransport?.base ?? null,
      bridgeHandle: openRender.bridgeHandle ?? "",
      frameGeneration: openRender.frameGeneration,
      renewSession: async () => {
        const again = await openGoatAppRender(appId, artifactRenderShell(), { transport: resolveAppsHttpTransport() });
        if (!again.ok) {
          if (again.code === "network_error" || again.code === "host_unavailable") throw new Error(again.code);
          return null;
        }
        // Asked after the new session exists, so that a right that was taken away meanwhile counts.
        const installed = await getGoatApp(appId, resolveAppsHttpTransport());
        const { bridgeHandle, frameGeneration, versionId, capabilities } = again.value;
        // The page on screen has to be the same app with the same rights. Any other opens as a new page.
        const same = installed.ok && pageKey(installed.value) === pageKey(app) && versionId === openRender.versionId && JSON.stringify(capabilities) === JSON.stringify(openRender.capabilities);
        if (!same || !bridgeHandle || !iframe.isConnected) {
          void closeGoatAppRender(appId, frameGeneration, resolveAppsHttpTransport());
          void goatAppsStore.refresh();
          return null;
        }
        generation.current = frameGeneration;
        return { bridgeHandle, frameGeneration };
      },
      fetcher: currentTransport?.fetcher,
      rpcTransport: currentTransport,
      documentLoads: targetLoads,
      onComposerChip: (chip) => {
        attachAppComposerChip(chip, targetDraftKey.current);
        goatAppsStore.noteSelectionChip(appId, chip.label, chip.summary);
        props.onChipAttached?.(chip);
      },
      onToolResultSubmit: (payload) => submitAppToolResult(payload, currentTransport),
    });

    const detachHostedDoc = inject && currentTransport
      ? attachSidebarDocument(iframe, app, slot, currentTransport, openRender.renderUrl, () => setOpenError(t("goatApps.sidebar.paused")))
      : currentHosted
      ? attachHostedDocument(
          iframe,
          readHostedRender(currentHosted, openRender as unknown as ArtifactRender),
          (message) => setOpenError(message),
        )
      : null;

    let loads = 0;
    const onLoad = () => {
      loads += 1;
      if (loads === targetLoads) {
        cancelReveal?.();
        cancelReveal = scheduleDoubleRafReveal(() => setShown(true));
      }
    };
    iframe.addEventListener("load", onLoad);
    return () => {
      cancelReveal?.();
      iframe.removeEventListener("load", onLoad);
      detachHostedDoc?.();
      detachBridge();
    };
  });

  return { activeSelection, reloadNonce, setReloadNonce, shown, openError,
    openRender, resolvedRenderSrc, attachSession, attachFrame };
}
