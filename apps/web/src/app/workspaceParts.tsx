// Small workspace pieces that subscribe to the host on their own so the workspace does not re-render with the cards.
import { type ReactNode } from "react";
import { shallowEqual, useClient, useHostSelector } from "../host/HostProvider.tsx";
import { type BotRowData, type HostState } from "../host/store.ts";
import { useUi } from "../ui-state/uiState.ts";
import { useReadBaselines } from "../threads/useReadBaselines.ts";
import { hasActiveLocalRunningThread, readGoat2DesktopBridge, useDesktopBridges, useLocalKeepAwakeSetting } from "../desktop/useDesktopBridges.ts";
import { useWebT } from "../i18n/index.ts";
import { useRemoteReadSync } from "../threads/useRemoteReadSync.ts";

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
    hasRunningLocal, rows, activeThreadId: ui.mode === "threads" ? ui.threadId : null, setUi,
    ready: cardsCaughtUp, keepAwakeWhileAgentsWork,
  });
  return null;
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

export function Disconnected() {
  const webT = useWebT();
  const connection = useHostSelector((s) => s.connection, Object.is);
  // P1-01.5: a host that refused this device shows nothing it sent and says why (v1 availability.ts:89).
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
  return (
    <div style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>
      {refused ? webT("app.deviceRefused") : connection === "open" ? webT("app.loadingBots") : webT("app.disconnectedBots")}
    </div>
  );
}
