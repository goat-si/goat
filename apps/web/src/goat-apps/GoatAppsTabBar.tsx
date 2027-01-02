import { useState, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import "../i18n/groups/goatApps.ts";
import { Menu, MenuItem, MenuPopup, MenuSeparator, MenuTrigger } from "../components/ui/menu";
import { toastManager } from "../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useWebT } from "../i18n/index.ts";
import type { RightPanelSurface } from "../rightPanelStore.ts";
import { appPageId, APPS_PAGE, isAppPageOutdated, pageKey, useAppPages } from "./appPages.ts";
import { appsOffered } from "./deferredApps.ts";
import { reloadGoatAppPage } from "./GoatAppFrame.tsx";
import { AppKindIcon, AppsGridIcon, CloseGlyph, DockPanelIcon, FullTabIcon, RefreshGlyph, ShieldCheckIcon } from "./GoatAppsIcons.tsx";
import { goatAppsStore, useGoatAppsState } from "./GoatAppsStore.ts";
import { openGoatAppsHub } from "./navigation.ts";
import type { InstalledGoatApp } from "./types.ts";
import { updateApp } from "./updateApp.ts";
import { goatAppHasDeviation, offeredUpdate, updateCheckOf, useUpdateChecks } from "./updateChecks.ts";

const NO_PENDING_SURFACES: ReadonlySet<string> = new Set();

function AppOverflowGlyph({ size = 16 }: { readonly size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" aria-hidden="true" focusable="false" style={{ flexShrink: 0 }}>
      <circle cx="5" cy="10" r="1.25" fill="none" stroke="currentColor" strokeWidth={1.75} />
      <circle cx="10" cy="10" r="1.25" fill="none" stroke="currentColor" strokeWidth={1.75} />
      <circle cx="15" cy="10" r="1.25" fill="none" stroke="currentColor" strokeWidth={1.75} />
    </svg>
  );
}

function UpdateArrowGlyph({ size = 14 }: { readonly size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" aria-hidden="true" focusable="false" style={{ flexShrink: 0 }}>
      <path d="M10 14.5V4.5M6.25 8.25 10 4.5l3.75 3.75M4.5 16h11" fill="none" stroke="currentColor" strokeWidth={1.5} strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export interface GoatAppTabCloseActions {
  readonly onClose: () => void;
  readonly onCloseOthers?: (() => void) | undefined;
  readonly closeOthersDisabled?: boolean | undefined;
  readonly onCloseToRight?: (() => void) | undefined;
  readonly closeToRightDisabled?: boolean | undefined;
  readonly onCloseAll?: (() => void) | undefined;
  readonly closeAllDisabled?: boolean | undefined;
}

export interface GoatAppUtilityMenuProps {
  readonly app: InstalledGoatApp;
  readonly place: string;
  readonly slot: "right_dock" | "tab";
  readonly open?: boolean | undefined;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
  readonly contextAnchor?: { readonly x: number; readonly y: number } | null | undefined;
  readonly showTrigger?: boolean | undefined;
  readonly tabCloseActions?: GoatAppTabCloseActions | undefined;
  readonly onOpenPermissions: () => void;
  readonly onOpenInRightDock?: (() => void) | undefined;
  readonly onOpenFullTab?: (() => void) | undefined;
  readonly onReload?: (() => void) | undefined;
}

export function GoatAppUtilityMenu(props: GoatAppUtilityMenuProps) {
  const { app, place, slot, open, onOpenChange, contextAnchor, showTrigger = true, tabCloseActions } = props;
  const t = useWebT();
  const pageId = appPageId(place, app.manifest.id);
  const page = useAppPages((state) => state.pages[pageId]);
  const ended = useAppPages((state) => state.ended[pageId]);
  const offer = offeredUpdate(app, useUpdateChecks());
  const moreActionsLabel = t("sidebar.projects.moreActionsFor", { name: app.manifest.name });
  const levelLabel = app.manifest.level === 2 ? t("goatApps.level2Short") : t("goatApps.level1Short");
  const isOutdated = page !== undefined && (isAppPageOutdated(pageId) || pageKey(page.app) !== pageKey(app));
  const statusLabel = !app.manifest.ui
    ? t("goatApps.headless")
    : page && !isOutdated
      ? t("rail.account.statusConnected")
      : ended
        ? t("sidebar.status.idle")
        : t("rail.account.statusDisconnected");

  const virtualAnchor = contextAnchor
    ? {
        getBoundingClientRect: () =>
          DOMRect.fromRect({ x: contextAnchor.x, y: contextAnchor.y, width: 0, height: 0 }),
      }
    : undefined;

  const handleReload = () => {
    if (props.onReload) props.onReload();
    else reloadGoatAppPage(place, app);
  };

  const handleUpdate = async () => {
    const done = offer && await updateApp(app, offer);
    // The menu is gone by then, and the page of the app has no other place for it.
    if (done && !done.ok) toastManager.add({ type: "error", title: t("goatApps.update.failedTitle", { name: app.manifest.name }), description: done.message });
  };

  return (
    <Menu
      {...(open !== undefined ? { open } : {})}
      {...(onOpenChange ? { onOpenChange } : {})}
    >
      {showTrigger ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <MenuTrigger
                render={
                  <button
                    type="button"
                    className="goat-app-overflow-btn"
                    aria-label={moreActionsLabel}
                    data-goat-app-overflow-trigger={app.manifest.id}
                  />
                }
              />
            }
          >
            <AppOverflowGlyph size={16} />
          </TooltipTrigger>
          <TooltipPopup side="bottom">{moreActionsLabel}</TooltipPopup>
        </Tooltip>
      ) : null}
      <MenuPopup
        align={virtualAnchor ? "start" : "end"}
        anchor={virtualAnchor}
        side="bottom"
        sideOffset={virtualAnchor ? 2 : 6}
        data-goat-app-overflow-menu={app.manifest.id}
      >
        {slot === "right_dock" && props.onOpenFullTab ? (
          <MenuItem data-goat-app-menu-action="open-full-tab" onClick={props.onOpenFullTab}>
            <FullTabIcon size={14} />
            <span>{t("goatApps.actions.openFullTab")}</span>
          </MenuItem>
        ) : null}
        {slot === "tab" && props.onOpenInRightDock ? (
          <MenuItem data-goat-app-menu-action="open-in-dock" onClick={props.onOpenInRightDock}>
            <DockPanelIcon size={14} />
            <span>{t("goatApps.actions.openInDock")}</span>
          </MenuItem>
        ) : null}
        <MenuItem data-goat-app-menu-action="permissions" onClick={props.onOpenPermissions}>
          <ShieldCheckIcon size={14} />
          <span>{t("goatApps.permissions.title")}</span>
        </MenuItem>
        <MenuItem data-goat-app-menu-action="reload" onClick={handleReload}>
          <RefreshGlyph size={14} />
          <span>{t("goatApps.actions.reload")}</span>
        </MenuItem>
        {offer ? (
          <MenuItem data-goat-app-menu-action="update" onClick={() => void handleUpdate()}>
            <UpdateArrowGlyph size={14} />
            <span>{t("browser.saveLogin.update")}</span>
          </MenuItem>
        ) : null}
        {tabCloseActions ? (
          <>
            <MenuSeparator />
            <MenuItem data-goat-app-menu-action="close" onClick={tabCloseActions.onClose}>
              <span>{t("common.memoryPromptClose")}</span>
            </MenuItem>
            {tabCloseActions.onCloseOthers ? (
              <MenuItem
                data-goat-app-menu-action="close-others"
                disabled={tabCloseActions.closeOthersDisabled}
                onClick={tabCloseActions.onCloseOthers}
              >
                <span>{t("rightPanel.closeOthers")}</span>
              </MenuItem>
            ) : null}
            {tabCloseActions.onCloseToRight ? (
              <MenuItem
                data-goat-app-menu-action="close-to-right"
                disabled={tabCloseActions.closeToRightDisabled}
                onClick={tabCloseActions.onCloseToRight}
              >
                <span>{t("rightPanel.closeRight")}</span>
              </MenuItem>
            ) : null}
            {tabCloseActions.onCloseAll ? (
              <MenuItem
                data-goat-app-menu-action="close-all"
                disabled={tabCloseActions.closeAllDisabled}
                onClick={tabCloseActions.onCloseAll}
              >
                <span>{t("rightPanel.closeAll")}</span>
              </MenuItem>
            ) : null}
          </>
        ) : null}
        <MenuSeparator />
        <div className="goat-app-menu-footer" data-goat-app-menu-footer="">
          <span data-goat-app-menu-version="">{`v${app.manifest.version}`}</span>
          <span aria-hidden="true">·</span>
          <span data-goat-app-menu-level="">{levelLabel}</span>
          <span aria-hidden="true">·</span>
          <span data-goat-app-menu-status="">{statusLabel}</span>
        </div>
      </MenuPopup>
    </Menu>
  );
}

export interface RightPanelGoatAppControls {
  readonly overflowControl: ReactNode;
  readonly contextMenu: ReactNode;
  readonly pendingSurfaceIds: ReadonlySet<string>;
  readonly onContextMenuCapture: (event: ReactMouseEvent<HTMLDivElement>) => void;
  readonly clearClosedPermissions: (closed: readonly RightPanelSurface[]) => void;
}

export function useRightPanelGoatAppControls(params: {
  readonly place: string;
  readonly surfaces: readonly RightPanelSurface[];
  readonly activeSurface: RightPanelSurface | null;
  readonly onActivateSurface: (surfaceId: string) => void;
  readonly onCloseSurface: (surface: RightPanelSurface) => void;
  readonly onCloseOtherSurfaces: (surface: RightPanelSurface) => void;
  readonly onCloseSurfacesToRight: (surface: RightPanelSurface) => void;
  readonly onCloseAllSurfaces: () => void;
}): RightPanelGoatAppControls {
  const { place, surfaces, activeSurface } = params;
  const [menuState, setMenuState] = useState<{
    readonly source: "button" | "context";
    readonly surfaceId: string;
    readonly appId: string;
    readonly anchor: { readonly x: number; readonly y: number } | null;
  } | null>(null);
  const offered = appsOffered();
  const hasAppSurface = offered && surfaces.some((surface) => surface.kind === "goat-app");
  const snap = useGoatAppsState();
  const checks = useUpdateChecks();
  if (hasAppSurface) goatAppsStore.ensureLoaded();

  const findInstalled = (appId: string) => snap.installed.find((entry) => entry.manifest.id === appId) ?? null;
  const activeApp = offered && activeSurface?.kind === "goat-app" ? findInstalled(activeSurface.appId) : null;
  const contextApp = offered && menuState?.source === "context" ? findInstalled(menuState.appId) : null;

  const pendingSurfaceIds = (() => {
    if (!hasAppSurface) return NO_PENDING_SURFACES;
    let ids: Set<string> | null = null;
    for (const surface of surfaces) {
      if (surface.kind !== "goat-app") continue;
      const installed = findInstalled(surface.appId);
      if (installed && goatAppHasDeviation(installed, checks)) {
        if (ids === null) ids = new Set<string>();
        ids.add(surface.id);
      }
    }
    return ids ?? NO_PENDING_SURFACES;
  })();

  const onContextMenuCapture = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (!hasAppSurface) return;
    const tabEl = (event.target instanceof Element ? event.target : null)?.closest<HTMLElement>("[data-right-panel-tab]");
    const tabList = tabEl?.closest('[role="tablist"]');
    if (!tabEl || !tabList) return;
    const idx = [...tabList.querySelectorAll<HTMLElement>("[data-right-panel-tab]")].indexOf(tabEl);
    const clickedSurface = idx >= 0 ? surfaces[idx] : undefined;
    if (!clickedSurface || clickedSurface.kind !== "goat-app") return;
    const targetApp = findInstalled(clickedSurface.appId);
    if (!targetApp) return;
    event.preventDefault();
    event.stopPropagation();
    setMenuState({
      source: "context",
      surfaceId: clickedSurface.id,
      appId: targetApp.manifest.id,
      anchor: { x: event.clientX, y: event.clientY },
    });
  };

  const openFullTab = (appId: string) => {
    goatAppsStore.openTab(appId);
    openGoatAppsHub(appId);
  };

  const clearClosedPermissions = (closed: readonly RightPanelSurface[]) => {
    for (const surface of closed) {
      if (surface.kind === "goat-app") {
        goatAppsStore.setPermissionsOpen(appPageId(place, surface.appId), false);
      }
    }
  };

  const overflowControl = activeApp && activeSurface?.kind === "goat-app" ? (
    <GoatAppUtilityMenu
      app={activeApp}
      place={place}
      slot="right_dock"
      open={menuState?.source === "button" && menuState.appId === activeApp.manifest.id}
      onOpenChange={(nextOpen) =>
        setMenuState(
          nextOpen ? { source: "button", surfaceId: activeSurface.id, appId: activeApp.manifest.id, anchor: null } : null,
        )
      }
      onOpenPermissions={() => goatAppsStore.togglePermissionsOpen(appPageId(place, activeApp.manifest.id))}
      onOpenFullTab={() => openFullTab(activeApp.manifest.id)}
    />
  ) : null;

  const contextSurface = menuState?.source === "context" ? surfaces.find((entry) => entry.id === menuState.surfaceId) : undefined;
  const contextIndex = contextSurface ? surfaces.findIndex((entry) => entry.id === contextSurface.id) : -1;
  const contextMenu = contextApp && menuState?.source === "context" ? (
    <GoatAppUtilityMenu
      app={contextApp}
      place={place}
      slot="right_dock"
      showTrigger={false}
      open
      contextAnchor={menuState.anchor}
      onOpenChange={(nextOpen) => {
        if (!nextOpen) setMenuState(null);
      }}
      tabCloseActions={contextSurface ? {
        onClose: () => params.onCloseSurface(contextSurface),
        onCloseOthers: () => params.onCloseOtherSurfaces(contextSurface),
        closeOthersDisabled: surfaces.length <= 1,
        onCloseToRight: () => params.onCloseSurfacesToRight(contextSurface),
        closeToRightDisabled: contextIndex < 0 || contextIndex >= surfaces.length - 1,
        onCloseAll: () => params.onCloseAllSurfaces(),
        closeAllDisabled: surfaces.length === 0,
      } : undefined}
      onOpenPermissions={() => {
        const pageId = appPageId(place, contextApp.manifest.id);
        const isInactive = activeSurface?.id !== menuState.surfaceId;
        params.onActivateSurface(menuState.surfaceId);
        if (isInactive) goatAppsStore.setPermissionsOpen(pageId, true);
        else goatAppsStore.togglePermissionsOpen(pageId);
      }}
      onOpenFullTab={() => openFullTab(contextApp.manifest.id)}
    />
  ) : null;

  return { overflowControl, contextMenu, pendingSurfaceIds, onContextMenuCapture, clearClosedPermissions };
}

export function GoatAppsTabBar({
  openTabIds,
  activeTabId,
  installedById,
  onOpenPermissions,
  onOpenInRightDock,
}: {
  readonly openTabIds: readonly string[];
  readonly activeTabId: string | null;
  readonly installedById: ReadonlyMap<string, InstalledGoatApp>;
  readonly onOpenPermissions?: ((app: InstalledGoatApp, mode?: "toggle" | "open") => void) | undefined;
  readonly onOpenInRightDock?: ((app: InstalledGoatApp) => void) | undefined;
}) {
  const t = useWebT();
  const checks = useUpdateChecks();
  const [menuState, setMenuState] = useState<{
    readonly source: "button" | "context";
    readonly appId: string;
    readonly anchor: { readonly x: number; readonly y: number } | null;
  } | null>(null);

  if (openTabIds.length === 0) return null;

  const activeTabApp = activeTabId ? (installedById.get(activeTabId) ?? null) : null;
  const contextTabApp = menuState?.source === "context" ? (installedById.get(menuState.appId) ?? null) : null;

  const handleTabContextMenu = (event: ReactMouseEvent, tabApp: InstalledGoatApp) => {
    event.preventDefault();
    event.stopPropagation();
    setMenuState({
      source: "context",
      appId: tabApp.manifest.id,
      anchor: { x: event.clientX, y: event.clientY },
    });
  };

  return (
    <div className="goat-apps-tabbar">
      <div className="goat-apps-tabbar-list" role="tablist" aria-label={t("goatApps.tabs.aria")}>
        <button
          type="button"
          role="tab"
          aria-selected={activeTabId === null}
          className={activeTabId === null ? "goat-apps-tab goat-apps-tab-active" : "goat-apps-tab"}
          onClick={() => goatAppsStore.showHub()}
        >
          <AppsGridIcon size={13} />
          <span>{t("goatApps.hub.title")}</span>
        </button>
        {openTabIds.map((tabId) => {
          const tabApp = installedById.get(tabId);
          if (!tabApp) return null;
          const active = activeTabId === tabId;
          const hasDeviation = goatAppHasDeviation(tabApp, checks), check = updateCheckOf(tabApp, checks);
          const deviationDescription = hasDeviation
            ? [
                tabApp.remix?.active ? t("goatApps.remix.badge") : null,
                offeredUpdate(tabApp, checks) ? t("browser.saveLogin.update") : null,
                check?.state === "digest_changed_warning" && check.release ? t("goatApps.update.digestChanged", { tag: check.release.tag }) : null,
                tabApp.permissions.network ? t("goatApps.permissions.network.label") : null,
                (tabApp.notGranted && tabApp.notGranted.length > 0) ||
                (tabApp.manifest.level === 2 && tabApp.sidecarConsentAccepted === false)
                  ? t("goatApps.permissions.needsApproval")
                  : null,
              ]
                .filter(Boolean)
                .join(", ")
            : undefined;
          return (
            <div
              key={tabId}
              className={active ? "goat-apps-tab goat-apps-tab-active" : "goat-apps-tab"}
              data-full-tab={tabId}
              onContextMenu={(event) => handleTabContextMenu(event, tabApp)}
            >
              <button
                type="button"
                role="tab"
                aria-selected={active}
                aria-description={deviationDescription}
                className="goat-apps-tab-select"
                onClick={() => goatAppsStore.openTab(tabId)}
              >
                <AppKindIcon icon={tabApp.manifest.ui?.icon ?? "apps"} size={13} />
                <span>{tabApp.manifest.name}</span>
                {hasDeviation ? (
                  <span className="goat-app-deviation-dot" data-goat-app-deviation="" aria-hidden="true" />
                ) : null}
              </button>
              <button
                type="button"
                className="goat-apps-tab-close"
                aria-label={t("goatApps.actions.closeTab", { name: tabApp.manifest.name })}
                onClick={() => goatAppsStore.closeTab(tabId)}
              >
                <CloseGlyph size={12} />
              </button>
            </div>
          );
        })}
      </div>

      {activeTabApp ? (
        <div className="goat-apps-tabbar-actions">
          <GoatAppUtilityMenu
            app={activeTabApp}
            place={APPS_PAGE}
            slot="tab"
            open={menuState?.source === "button" && menuState.appId === activeTabApp.manifest.id}
            onOpenChange={(nextOpen) =>
              setMenuState(nextOpen ? { source: "button", appId: activeTabApp.manifest.id, anchor: null } : null)
            }
            onOpenPermissions={() => onOpenPermissions?.(activeTabApp, "toggle")}
            onOpenInRightDock={onOpenInRightDock ? () => onOpenInRightDock(activeTabApp) : undefined}
          />
        </div>
      ) : null}

      {contextTabApp && menuState?.source === "context" ? (
        <GoatAppUtilityMenu
          app={contextTabApp}
          place={APPS_PAGE}
          slot="tab"
          showTrigger={false}
          open
          contextAnchor={menuState.anchor}
          onOpenChange={(nextOpen) => {
            if (!nextOpen) setMenuState(null);
          }}
          tabCloseActions={{ onClose: () => goatAppsStore.closeTab(contextTabApp.manifest.id) }}
          onOpenPermissions={() => {
            const wasActive = activeTabId === contextTabApp.manifest.id;
            goatAppsStore.openTab(contextTabApp.manifest.id);
            onOpenPermissions?.(contextTabApp, wasActive ? "toggle" : "open");
          }}
          onOpenInRightDock={onOpenInRightDock ? () => onOpenInRightDock(contextTabApp) : undefined}
        />
      ) : null}
    </div>
  );
}
