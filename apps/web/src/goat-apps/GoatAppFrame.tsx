import { useRef, useState, type ReactNode } from "react";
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
import { goatAppsStore, useAgreedRevision, useGoatAppSelectionChip } from "./GoatAppsStore.ts";
import { AppKindIcon, DockPanelIcon, FullTabIcon, RefreshGlyph, ShieldCheckIcon } from "./GoatAppsIcons.tsx";
import { hasLostReach, reachOf, type AppOpenRender, type ComposerAppChip, type InstalledGoatApp } from "./types.ts";

export interface GoatAppFrameProps {
  readonly app: InstalledGoatApp;
  readonly slot: "right_dock" | "tab";
  /** What an app without a page shows here. */
  readonly noPage: ReactNode;
  readonly targetDraftKey?: string | null | undefined;
  readonly onOpenPermissions?: (() => void) | undefined;
  readonly onOpenInRightDock?: (() => void) | undefined;
  readonly onOpenFullTab?: (() => void) | undefined;
  readonly onChipAttached?: ((chip: ComposerAppChip) => void) | undefined;
}

/**
 * The version and the rights that a page was loaded with. The host ends the page when one of them changes.
 * With an older host, which gives no revisions, another order of the addresses counts too.
 */
const pageKey = (app: InstalledGoatApp) => JSON.stringify([app.manifest.id, app.bundleId, app.source.commitSha,
  app.permissions.storage, app.permissions.composerChip, app.revision === undefined ? reachOf(app) : reachOf(app).toSorted(),
  app.sidecarConsentAccepted, Boolean(app.manifest.runtime.remoteMcp)]);

/** Needs the id of the app as its key. */
export function GoatAppFrame(props: GoatAppFrameProps) {
  const { slot } = props;
  const t = useWebT();
  // The app as the host had it when it opened the page on screen, and the number of that page here.
  const [page, setPage] = useState({ app: props.app, load: 0 });
  const agreed = useAgreedRevision(props.app.manifest.id);
  const reload = () => setPage({ app: props.app, load: page.load + 1 });
  const changed = pageKey(page.app) !== pageKey(props.app);
  // An older host gives no revisions and does not say what it opened a page with. There any difference counts.
  const isOlderHost = props.app.revision === undefined;
  const lostReach = isOlderHost ? String(reachOf(page.app)) !== String(reachOf(props.app)) : hasLostReach(page.app, props.app);
  // Someone else's change leaves the page and what was typed there on screen. A page that lost an address goes at once.
  if (lostReach || (changed && (!page.app.manifest.ui || (page.app.revision ?? Infinity) < agreed))) reload();
  // The page is right for this revision too, so nothing that was agreed to until now can load it again later.
  else if (!changed && page.app !== props.app) setPage({ ...page, app: props.app });
  const { app } = page;
  const appId = app.manifest.id;
  const activeSelection = useGoatAppSelectionChip(appId);
  if (!app.manifest.ui) return props.noPage;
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
            <AppKindIcon icon={app.manifest.ui.icon ?? "apps"} size={15} />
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
              if (isOlderHost) void goatAppsStore.refreshApp(appId);
              reload();
            }}
          >
            <RefreshGlyph size={14} />
          </button>
        </div>
      </header>

      {changed ? (
        <div className="goat-app-inline-error" role="alert" data-goat-app-changed="">
          <span>{t("goatApps.frame.changed", { name: app.manifest.name })}</span>{" "}
          <button type="button" className="goat-app-btn-secondary" onClick={reload}>{t("goatApps.actions.reload")}</button>
        </div>
      ) : null}

      <AppPage key={page.load} {...props} app={app} onReload={reload}
        onOpened={(opened) => setPage((now) => ({ ...now, app: opened }))} />
    </section>
  );
}

interface AppPageProps extends GoatAppFrameProps {
  readonly onReload: () => void;
  readonly onOpened: (app: InstalledGoatApp) => void;
}

/** One loaded page. Loading it again makes a new one. */
function AppPage(props: AppPageProps) {
  const { app } = props;
  const t = useWebT();
  const { shown, openError, openRender, resolvedRenderSrc, attachSession, attachFrame } = useAppRender(props);
  return (
    <div ref={attachSession} className="goat-app-frame-host">
      {openError ? (
        <div className="goat-app-dock-empty" role="alert" data-goat-app-open-error="">
          <p className="goat-app-dock-empty-title">{app.manifest.name}</p>
          <p className="goat-app-dock-empty-body">{openError}</p>
          <div className="goat-app-dock-empty-actions">
            <button type="button" className="goat-app-btn-secondary" onClick={props.onReload}>
              {t("goatApps.actions.reload")}
            </button>
          </div>
        </div>
      ) : openRender && resolvedRenderSrc ? (
        <iframe key={openRender.frameGeneration} ref={attachFrame}
          className="goat-app-iframe" data-goat-app-frame={app.manifest.id}
          data-frame-generation={openRender.frameGeneration} data-shown={shown ? "true" : "false"}
          title={app.manifest.name}
          sandbox={app.permissions.network ? "allow-scripts allow-forms" : "allow-scripts"}
          allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY} referrerPolicy="no-referrer" src={resolvedRenderSrc}/>
      ) : null}
    </div>
  );
}

function useAppRender(props: AppPageProps) {
  const { app, slot } = props;
  // The panel keeps the frame when another thread comes on screen.
  const targetDraftKey = useLatestRef(props.targetDraftKey);
  const t = useWebT();
  const appId = app.manifest.id;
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
      // This window may not have heard yet of the rights that the page was opened with. It has to know them to tell when
      // the page has to go.
      if (res.value.app) {
        props.onOpened(res.value.app);
        goatAppsStore.show(res.value.app);
      }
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
        const transport = resolveAppsHttpTransport();
        const owner = goatAppsStore.generation;
        const again = await openGoatAppRender(appId, artifactRenderShell(), { transport });
        if (!again.ok) {
          if (again.code === "network_error" || again.code === "host_unavailable") throw new Error(again.code);
          return null;
        }
        const { bridgeHandle, frameGeneration, versionId, capabilities, app: opened } = again.value;
        // An older host is asked after the new session exists, so that a right that was taken away meanwhile counts.
        const asked = opened ? null : await getGoatApp(appId, transport);
        const installed = asked?.ok ? asked.value : opened;
        // Meanwhile the page can have gone, and the window can show the apps of another host.
        const isOpen = iframe.isConnected && owner === goatAppsStore.generation;
        if (isOpen && opened) goatAppsStore.show(opened);
        // The page on screen has to be the same app with the same rights. Any other opens as a new page.
        const same = installed && pageKey(installed) === pageKey(app) && versionId === openRender.versionId && JSON.stringify(capabilities) === JSON.stringify(openRender.capabilities);
        if (!isOpen || !same || !bridgeHandle) {
          void closeGoatAppRender(appId, frameGeneration, transport);
          if (isOpen) void goatAppsStore.refresh();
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

  return { shown, openError, openRender, resolvedRenderSrc, attachSession, attachFrame };
}
