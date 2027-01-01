import { deferredSurface } from "../deferredSurface.ts";
// Small workspace pieces that subscribe to the host on their own so the workspace does not re-render with the cards.
import { useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import { bootRetry, shallowEqual, useCardsSelector, useClient } from "../host/HostProvider.tsx";
import { desktopHostEndpoint, subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { type BotRowData, type HostState } from "../host/store.ts";
import { botThreadKey } from "../host/cardSelectors.ts";
import { poolMainReaderFor } from "../bot-home/poolMainBot.ts";
import { useUi } from "../ui-state/uiState.ts";
import { useReadBaselines } from "../threads/useReadBaselines.ts";
import { hasActiveLocalRunningThread, readGoat2DesktopBridge, useDesktopBridges, useLocalKeepAwakeSetting } from "../desktop/useDesktopBridges.ts";
import { useWebT } from "../i18n/index.ts";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { useRemoteReadSync } from "../threads/useRemoteReadSync.ts";
import { hasVisibleRunningThread, idleReclaimViewOf, useDesktopIdleReclaimSignals } from "../host/desktopIdleReclaim.ts";
import { deriveStatusBanners, StatusBanners, useHostDiskCritical } from "../threads/StatusBanners.tsx";
import { useWebLocale } from "../i18n/index.ts";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { BootScreen } from "../shell/BootScreen.tsx";
import { DesktopRestartCoordinator, V1Boundary, SidebarResizeHandle, type useThreadSidebarWidth } from "../surfaces.shell.ts";

export function WorkspaceCardSync({ ui, setUi, rows }: { ui: ReturnType<typeof useUi>[0]; setUi: ReturnType<typeof useUi>[1]; rows: BotRowData[] }) {
  const client = useClient();
  useReadBaselines(ui, setUi);
  useRemoteReadSync(ui.readPositions);
  const tracksPower = Boolean(readGoat2DesktopBridge()?.setPowerSaveBlock);
  const hasRunningLocal = useCardsSelector((s) => tracksPower && hasActiveLocalRunningThread(s.state.cards), Object.is);
  const cardsCaughtUp = useCardsSelector((s) => s.state.cardsCaughtUp, Object.is);
  const keepAwakeWhileAgentsWork = useLocalKeepAwakeSetting(client, tracksPower);
  useDesktopBridges({
    readCards: () => client.getSnapshot().state.cards,
    readBots: () => client.getSnapshot().state.bots,
    readPool: poolMainReaderFor(client).snapshot,
    hasRunningLocal, rows: rows.map((row) => ({ botId: row.botId, threadId: botThreadKey(row) })), activeThreadId: ui.mode === "threads" ? ui.threadId : null, setUi,
    ready: cardsCaughtUp, keepAwakeWhileAgentsWork,
  });
  // Keep highlighters during visible streams. Background turns on other machines must not starve idle memory reclaim.
  const activeBotRow = ui.mode === "bots" ? rows.find((row) => row.botId === ui.botId) : undefined;
  const activeBotThreadId = activeBotRow ? botThreadKey(activeBotRow) : null;
  const streaming = useCardsSelector((s) => hasVisibleRunningThread(s.state.cards, ui, activeBotThreadId), Object.is);
  useDesktopIdleReclaimSignals(idleReclaimViewOf(ui, streaming));
  return null;
}

export function DockedSidebar({ size, children }: { readonly size: ReturnType<typeof useThreadSidebarWidth>; readonly children: ReactNode }) {
  return (
    <div data-resizable-sidebar="">
      {children}
      <SidebarResizeHandle width={size.width} minWidth={size.minWidth} maxWidth={size.maxWidth} onCommitWidth={size.setWidth} onReset={size.resetWidth} />
    </div>
  );
}

export function WithHostCards({ render }: { render: (cards: HostState["cards"]) => ReactNode }) {
  const cards = useCardsSelector((s) => s.state.cards, Object.is);
  return <>{render(cards)}</>;
}

/** Bot rows are rebuilt for every new cards map; equal rows (same fields, same card objects) keep the previous array. */
export function botRowsEqual(a: BotRowData[], b: BotRowData[]): boolean {
  return a.length === b.length && a.every((row, i) => shallowEqual(row, b[i]));
}

function subscribeDesktopDownReason(cb: () => void): () => void {
  return subscribeDesktopHostEndpoint(cb);
}

function readDesktopHostDown(): boolean {
  return desktopHostEndpoint()?.status === "down";
}

function readDesktopDownReason(): string | null {
  const endpoint = desktopHostEndpoint();
  return endpoint?.status === "down" && endpoint.reason ? endpoint.reason : null;
}

/** #5725: Start Host is in the File menu on every platform (the app-name menu has none), and the Windows and Linux
 * windows hide their menu bar, so they are told to quit and reopen GOAT. */
function hostStartRetryHint(webT: ReturnType<typeof useWebT>): string {
  if (!isMacPlatform(typeof navigator === "undefined" ? "" : navigator.platform)) return webT("app.hostStartRelaunchHint");
  return webT("app.hostStartMenuHint", { menu: `${webT("desktop.file")} › ${webT("desktop.startHost")}` });
}

function readDesktopBusyPort(): number | null {
  const endpoint = desktopHostEndpoint();
  return endpoint?.status === "down" && endpoint.reasonKind === "port_busy" && endpoint.port !== undefined ? endpoint.port : null;
}

const DOWN_REASON_STYLE: CSSProperties = { maxWidth: 480, padding: "8px 12px", borderRadius: "calc(var(--radius-control) - 2px)", border: "1px solid var(--goat2-border, #ECECEC)", background: "var(--goat2-surface-subtle, #FAFAFA)", color: "var(--goat2-ink, #111215)", fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12, lineHeight: "17px", overflowWrap: "anywhere" };
const DOWN_HINT_STYLE: CSSProperties = { maxWidth: 440, fontSize: 12, lineHeight: "17px", color: "var(--goat2-faint, #8F8F8F)" };

/** Screens without a chat reserve a row below the top bar. Keep its tallest height during reconnect to avoid jumps. */
export function WorkspaceStatusBannerFallback({ mode, hasBot }: { mode: string; hasBot: boolean }) {
  return mode === "threads" || (mode === "bots" && hasBot) ? null : <WorkspaceStatusBanners />;
}

function WorkspaceStatusBanners() {
  const client = useClient();
  const locale = useWebLocale();
  const navigate = useNavigate();
  const connection = useCardsSelector((s) => s.connection, Object.is);
  const everConnected = useCardsSelector((s) => s.everConnected, Object.is);
  const disconnectCount = useCardsSelector((s) => s.disconnectCount, Object.is);
  const intentionallyClosed = useCardsSelector((s) => s.intentionallyClosed, Object.is);
  const demo = useCardsSelector((s) => s.demo, Object.is);
  const diskFull = useHostDiskCritical(client);
  const input = { everConnected, disconnectCount, intentionallyClosed, demo, diskFull, locale };
  const items = deriveStatusBanners({ ...input, connection });
  if (items.length === 0) return null;
  const banners = (shown: typeof items) => (
    <StatusBanners
      items={shown}
      onReconnect={() => client.reconnectNow()}
      onOpenStorage={() => void navigate({ to: "/settings/memory-storage", hash: "storage" })}
    />
  );
  const awayStates = connection !== "open" && everConnected ? (["closed", "connecting"] as const) : [];
  return (
    <div data-workspace-status-banner-fallback="" style={{ display: "grid", flexShrink: 0, gridTemplateColumns: "minmax(0, 1fr)", paddingTop: 2 }}>
      <div style={{ gridArea: "1 / 1" }}>{banners(items)}</div>
      {awayStates.filter((state) => state !== connection).map((state) => (
        <div key={state} aria-hidden="true" inert data-status-banner-room="" style={{ gridArea: "1 / 1", visibility: "hidden" }}>
          {banners(deriveStatusBanners({ ...input, connection: state }))}
        </div>
      ))}
    </div>
  );
}

function RefusedDevice() {
  const webT = useWebT();
  const client = useClient();
  const trying = useCardsSelector((s) => s.connection === "connecting", Object.is);
  return (
    <div data-device-refused="" style={{ alignItems: "center", display: "flex", flexDirection: "column", gap: 12, maxWidth: 420, textAlign: "center" }}>
      <div role="alert" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <div className="goat-boot-title" style={{ color: "var(--goat2-ink)" }}>{webT("app.deviceRefused")}</div>
        <div style={DOWN_HINT_STYLE}>{webT(readGoat2DesktopBridge() ? "app.deviceRefusedDesktopHint" : "app.deviceRefusedHint")}</div>
      </div>
      <button type="button" className="goat-boot-button" data-device-refused-retry="" disabled={trying} onClick={bootRetry(client) ?? (() => window.location.reload())}>{webT("app.boot.retry")}</button>
    </div>
  );
}

export function Disconnected() {
  const webT = useWebT();
  const connection = useCardsSelector((s) => s.connection, Object.is);
  // P1-01.5: a host that refused this device shows nothing it sent and says why (v1 availability.ts:89).
  const refused = useCardsSelector((s) => Boolean(s.accessRefused), Object.is);
  return (
    <div style={{ flex: 1, display: "flex", flexDirection: "column", alignItems: "center", justifyContent: "center", gap: 8, padding: 24, textAlign: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>
      {refused ? <RefusedDevice /> : <div>{connection === "open" ? webT("app.loadingBots") : webT("app.disconnectedBots")}</div>}
      <HostDownDiagnostic />
    </div>
  );
}

const DeferredOfflineUpdateButton = deferredSurface(
  () => import("../updates/UpdateButton.tsx").then((m) => m.UpdateButton),
  { failed: () => null },
);

export function OfflineUpdates() {
  if (typeof window === "undefined" || !window.goat2Desktop?.getUpdateState) return null;
  return <V1Boundary style={{ position: "fixed", bottom: 8, left: 8, zIndex: 1 }}><DeferredOfflineUpdateButton /><DesktopRestartCoordinator /></V1Boundary>;
}

/** Until the first account response, keep the boot screen through retries and explain terminal failures there. */
export function BootDisconnected() {
  return <><BootConnection /><OfflineUpdates /></>;
}

function BootConnection() {
  const webT = useWebT();
  const client = useClient();
  const refused = useCardsSelector((s) => Boolean(s.accessRefused), Object.is);
  const downReason = useSyncExternalStore(subscribeDesktopDownReason, readDesktopDownReason, () => null);
  const hostDown = useSyncExternalStore(subscribeDesktopDownReason, readDesktopHostDown, () => false);
  if (refused) {
    return <BootScreen busy={false}><RefusedDevice /></BootScreen>;
  }
  if (downReason !== null) return <BootScreen busy={false}><HostDownDiagnostic /></BootScreen>;
  if (hostDown) {
    // The desktop reported the host down without a reason (hostEndpoint.ts HOST_DOWN): no retry is under way here.
    return (
      <BootScreen busy={false}>
        <p className="goat-boot-text" role="alert" data-boot-host-down="">{webT("app.boot.hostDown")}</p>
        <div style={DOWN_HINT_STYLE}>{hostStartRetryHint(webT)}</div>
      </BootScreen>
    );
  }
  return <BootScreen phase="connecting" retry={bootRetry(client)} />;
}

/** Localize busy-port errors and keep the raw reason available in Technical details. */
function HostDownDiagnostic() {
  const webT = useWebT();
  const connection = useCardsSelector((s) => s.connection, Object.is);
  const refused = useCardsSelector((s) => Boolean(s.accessRefused), Object.is);
  const downReason = useSyncExternalStore(subscribeDesktopDownReason, readDesktopDownReason, () => null);
  const busyPort = useSyncExternalStore(subscribeDesktopDownReason, readDesktopBusyPort, () => null);
  if (refused || connection === "open" || downReason === null) return null;
  if (busyPort === null) {
    return (
      <>
        <div role="alert" data-host-down-reason="" style={DOWN_REASON_STYLE}>
          {downReason}
        </div>
        <div style={DOWN_HINT_STYLE}>{hostStartRetryHint(webT)}</div>
      </>
    );
  }
  return (
    <>
      <div role="alert" data-host-port-busy="" style={{ display: "flex", flexDirection: "column", gap: 4, maxWidth: 480 }}>
        <div style={{ color: "var(--goat2-ink, #111215)", fontWeight: 600 }}>{webT("app.hostPortBusy.title", { port: busyPort })}</div>
        <div style={{ fontSize: 12, lineHeight: "17px" }}>{webT("app.hostPortBusy.guidance")}</div>
        <div style={{ fontSize: 12, lineHeight: "17px" }}>{hostStartRetryHint(webT)}</div>
      </div>
      <details data-host-down-reason="" style={{ maxWidth: 480, fontSize: 12, lineHeight: "17px" }}>
        <summary style={{ cursor: "pointer" }}>{webT("onboardingDiag.technicalDetails")}</summary>
        <div style={{ ...DOWN_REASON_STYLE, marginTop: 6, textAlign: "start" }}>{downReason}</div>
      </details>
    </>
  );
}

/** Once chat is visible, show the desktop's failure reason above it instead of on the boot screen. */
export function DesktopHostDownBanner() {
  const connection = useCardsSelector((s) => s.connection, Object.is);
  const refused = useCardsSelector((s) => Boolean(s.accessRefused), Object.is);
  const downReason = useSyncExternalStore(subscribeDesktopDownReason, readDesktopDownReason, () => null);
  if (refused || connection === "open" || downReason === null) return null;
  return (
    <div data-desktop-host-down-banner="" style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 6, padding: "10px 20px", borderBottom: "1px solid var(--goat2-border)", background: "var(--goat2-surface-subtle)", color: "var(--goat2-muted)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, textAlign: "center" }}>
      <HostDownDiagnostic />
    </div>
  );
}
