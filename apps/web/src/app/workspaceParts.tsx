// Small workspace pieces that subscribe to the host on their own so the workspace does not re-render with the cards.
import { useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import { bootRetry, shallowEqual, useClient, useHostSelector } from "../host/HostProvider.tsx";
import { desktopHostEndpoint, subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { type BotRowData, type HostState } from "../host/store.ts";
import { botThreadKey } from "../host/cardSelectors.ts";
import { poolMainReaderFor } from "../bot-home/poolMainBot.ts";
import { useUi } from "../ui-state/uiState.ts";
import { useReadBaselines } from "../threads/useReadBaselines.ts";
import { hasActiveLocalRunningThread, readGoat2DesktopBridge, useDesktopBridges, useLocalKeepAwakeSetting } from "../desktop/useDesktopBridges.ts";
import { useWebT } from "../i18n/index.ts";
import { isMacPlatform } from "../ui-state/shortcuts.ts";
import { useRemoteReadSync } from "../threads/useRemoteReadSync.ts";
import { hasRunningThread, idleReclaimViewOf, useDesktopIdleReclaimSignals } from "../host/desktopIdleReclaim.ts";
import { deriveStatusBanners, StatusBanners, useHostDiskCritical } from "../threads/StatusBanners.tsx";
import { useWebLocale } from "../i18n/index.ts";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { BootScreen } from "../shell/BootScreen.tsx";
import { SidebarResizeHandle, type useThreadSidebarWidth } from "../surfaces.shell.ts";
import { UpdateReadyBanner } from "../desktop/RestartCoordinators.tsx";
import type { DesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import { V1Boundary } from "../surfaces.ts";

/** Card-driven workspace effects subscribe to the host directly: thread read baselines (threads/readState.ts), remote threads' read marks sent to the machine that
 * owns them (threads/useRemoteReadSync.ts), and the desktop bridges (deep links, the power-save hold while a local run
 * is active). */
export function WorkspaceCardSync({ ui, setUi, rows }: { ui: ReturnType<typeof useUi>[0]; setUi: ReturnType<typeof useUi>[1]; rows: BotRowData[] }) {
  const client = useClient();
  useReadBaselines(ui, setUi);
  useRemoteReadSync(ui.readPositions);
  const tracksPower = Boolean(readGoat2DesktopBridge()?.setPowerSaveBlock);
  const hasRunningLocal = useHostSelector((s) => tracksPower && hasActiveLocalRunningThread(s.state.cards), Object.is);
  const cardsCaughtUp = useHostSelector((s) => s.state.cardsCaughtUp, Object.is);
  const keepAwakeWhileAgentsWork = useLocalKeepAwakeSetting(client, tracksPower);
  useDesktopBridges({
    readCards: () => client.getSnapshot().state.cards,
    readBots: () => client.getSnapshot().state.bots,
    readPool: poolMainReaderFor(client).snapshot,
    hasRunningLocal, rows: rows.map((row) => ({ botId: row.botId, threadId: botThreadKey(row) })), activeThreadId: ui.mode === "threads" ? ui.threadId : null, setUi,
    ready: cardsCaughtUp, keepAwakeWhileAgentsWork,
  });
  // Perf-R1: view changes and stream state for the desktop app's idle memory reclaim; P14-6: and for the page's own
  // (lib/idleMemoryReclaim.ts), which keeps highlighters while a turn streams, in every browser.
  const streaming = useHostSelector((s) => hasRunningThread(s.state.cards), Object.is);
  useDesktopIdleReclaimSignals(idleReclaimViewOf(ui, streaming));
  return null;
}

/** The sidebar in its own column, with the handle at its edge that sets the width. */
export function DockedSidebar({ size, children }: { readonly size: ReturnType<typeof useThreadSidebarWidth>; readonly children: ReactNode }) {
  return (
    <div data-resizable-sidebar="">
      {children}
      <SidebarResizeHandle width={size.width} minWidth={size.minWidth} maxWidth={size.maxWidth} onCommitWidth={size.setWidth} onReset={size.resetWidth} />
    </div>
  );
}

/** The cards map for a screen that lists cards (usage, settings, the split pane and its picker): it re-renders with the
 * cards, the workspace around it does not. */
export function WithHostCards({ render }: { render: (cards: HostState["cards"]) => ReactNode }) {
  const cards = useHostSelector((s) => s.state.cards, Object.is);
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

/** The port another server holds when the desktop says the host could not bind it (#5624). */
function readDesktopBusyPort(): number | null {
  const endpoint = desktopHostEndpoint();
  return endpoint?.status === "down" && endpoint.reasonKind === "port_busy" && endpoint.port !== undefined ? endpoint.port : null;
}

const DOWN_REASON_STYLE: CSSProperties = { maxWidth: 480, padding: "8px 12px", borderRadius: "calc(var(--radius-control) - 2px)", border: "1px solid var(--goat2-border, #ECECEC)", background: "var(--goat2-surface-subtle, #FAFAFA)", color: "var(--goat2-ink, #111215)", fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12, lineHeight: "17px", overflowWrap: "anywhere" };
const DOWN_HINT_STYLE: CSSProperties = { maxWidth: 440, fontSize: 12, lineHeight: "17px", color: "var(--goat2-faint, #8F8F8F)" };

/** Shell-level H-41 reconnect & disk-full banner for screens without ThreadColumn or BotChat. It has its own row below the
 * top bar (Workspace renderTopBar), so it never lies over a page's head, tabs or search. While the host is away the row
 * keeps the height of the tallest text it shows on the way back, so its turns between lost and reconnecting move nothing. */
export function WorkspaceStatusBannerFallback() {
  const client = useClient();
  const locale = useWebLocale();
  const navigate = useNavigate();
  const connection = useHostSelector((s) => s.connection, Object.is);
  const everConnected = useHostSelector((s) => s.everConnected, Object.is);
  const disconnectCount = useHostSelector((s) => s.disconnectCount, Object.is);
  const intentionallyClosed = useHostSelector((s) => s.intentionallyClosed, Object.is);
  const demo = useHostSelector((s) => s.demo, Object.is);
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

/**
 * The rows between the top bar and the page. A ready update comes first: a connection lost after it then moves the page
 * and not its Restart button. status is false where the thread or the bot chat shows the host's state itself.
 */
export function WorkspaceBannerRows({ status, updates }: { readonly status: boolean; readonly updates?: DesktopUpdatesStore | undefined }) {
  return (
    <>
      <V1Boundary style={{ display: "contents" }}><UpdateReadyBanner {...(updates ? { store: updates } : {})} /></V1Boundary>
      {status ? <WorkspaceStatusBannerFallback /> : null}
    </>
  );
}

/** The host refused this device: why that can be, what helps, and Try again. */
function RefusedDevice() {
  const webT = useWebT();
  const client = useClient();
  const trying = useHostSelector((s) => s.connection === "connecting", Object.is);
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
  const connection = useHostSelector((s) => s.connection, Object.is);
  // P1-01.5: a host that refused this device shows nothing it sent and says why (v1 availability.ts:89).
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
  return (
    <div style={{ flex: 1, display: "flex", flexDirection: "column", alignItems: "center", justifyContent: "center", gap: 8, padding: 24, textAlign: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>
      {refused ? <RefusedDevice /> : <div>{connection === "open" ? webT("app.loadingBots") : webT("app.disconnectedBots")}</div>}
      <HostDownDiagnostic />
    </div>
  );
}

/**
 * Before the first account answer the workspace has nothing to show, so a host that is not reachable keeps the boot
 * screen: it says GOAT is connecting while the socket retries, and why it stopped when the host refused this device or
 * the desktop reported the host down for good (the same diagnostic as Disconnected, without a busy hairline).
 */
export function BootDisconnected() {
  const webT = useWebT();
  const client = useClient();
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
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

/** Why the desktop's host stopped for good and how to retry, while the page is not connected: a port another app holds
 * (#5624) named in the person's language with the raw line under Technical details, else the raw reason. Either way
 * the retry names a control the platform has (#5725, #5906: Windows and Linux hide the File menu). */
function HostDownDiagnostic() {
  const webT = useWebT();
  const connection = useHostSelector((s) => s.connection, Object.is);
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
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

/** #5906: a workspace that already has a bot or threads shows its chat while the host is down, which only said
 * "offline" and hid the cause the desktop had classified. This strip carries the same diagnostic above it. */
export function DesktopHostDownBanner() {
  const connection = useHostSelector((s) => s.connection, Object.is);
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
  const downReason = useSyncExternalStore(subscribeDesktopDownReason, readDesktopDownReason, () => null);
  if (refused || connection === "open" || downReason === null) return null;
  return (
    <div data-desktop-host-down-banner="" style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 6, padding: "10px 20px", borderBottom: "1px solid var(--goat2-border)", background: "var(--goat2-surface-subtle)", color: "var(--goat2-muted)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, textAlign: "center" }}>
      <HostDownDiagnostic />
    </div>
  );
}
