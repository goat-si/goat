// The main workspace's right panel host (rightPanel/panelHost.ts): whose panel this window can show, and how Bot Chat shows
// its bot's panel where the overview is.
import { Suspense, useEffect } from "react";
import { ARTIFACTS_PAGE_PANEL_ID } from "../artifacts/navigation.ts";
import { subscribeBotPanelFileOpens } from "../bot-home/botPanelFileOpens.ts";
import { useStableCallback } from "../hooks/useStableCallback";
import { botThreadKey } from "../host/cardSelectors.ts";
import type { HostClient } from "../host/client.ts";
import type { BotRowData } from "../host/store.ts";
import { installRightPanelHost } from "../rightPanel/panelHost.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { LazyAgentsPanel } from "../threads/thread-mode/agentsPanelLazy.tsx";
import { panelKeyOf, type useUi } from "../ui-state/uiState.ts";

type PanelRef = ReturnType<typeof rightPanelThreadRef>;

export function useWorkspacePanelHost({ ui, setUi, rows, bot, botPanelThreadId, client, botDiffThreadId, setBotDiffThreadId, openOverlay }: {
  readonly ui: ReturnType<typeof useUi>[0];
  readonly setUi: ReturnType<typeof useUi>[1];
  readonly rows: ReadonlyArray<BotRowData>;
  readonly bot: BotRowData | null | undefined;
  /** The bot thread's panel key: with its machine for a bot on another machine. */
  readonly botPanelThreadId: string | null;
  readonly client: HostClient;
  /** The bot thread whose own panel shows in place of the overview. */
  readonly botDiffThreadId: string | null;
  readonly setBotDiffThreadId: (threadId: string | null) => void;
  readonly openOverlay: () => void;
}) {
  // Shows the bot thread's own right panel in place of the inspector (its Back control returns to the inspector).
  const showBotThreadPanel = useStableCallback(() => {
    if (!bot?.threadId) return;
    setBotDiffThreadId(bot.threadId);
    setUi({ splitThreadId: null, panelThreadId: null, panelOpen: true });
    openOverlay();
  });
  // A file, folder or artifact opened for the bot's thread by code that knows no host (a reopened tab, a menu).
  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to the right-panel store for the shown bot thread's file opens.
  useEffect(
    () => (botPanelThreadId === null ? undefined : subscribeBotPanelFileOpens(botPanelThreadId, showBotThreadPanel)),
    [botPanelThreadId, showBotThreadPanel],
  );
  // The thread's panel, the bot's or the Artifacts page's. A worker's panel and the thread beside a Bot Chat belong to
  // other threads, so their links open outside this window.
  const panelRef = useStableCallback(() =>
    ui.mode === "threads" ? rightPanelThreadRef(panelKeyOf(ui))
      : ui.mode === "bots" ? (bot?.threadId && botPanelThreadId !== null ? rightPanelThreadRef(botPanelThreadId) : null)
      : ui.mode === "artifacts" ? rightPanelThreadRef(ARTIFACTS_PAGE_PANEL_ID)
      : null);
  const reveal = useStableCallback(() => {
    if (ui.mode === "bots") showBotThreadPanel();
  });
  const view = useStableCallback(() => {
    if (ui.mode !== "bots") return { key: JSON.stringify([ui.mode, panelKeyOf(ui)]), panel: true };
    const place = ui.splitThreadId ?? ui.panelThreadId ?? (bot?.threadId && botDiffThreadId === bot.threadId ? "panel" : "overview");
    return { key: JSON.stringify([ui.mode, botPanelThreadId, place]), panel: place === "panel" };
  });
  const openThread = useStableCallback((ref: PanelRef) => {
    const owner = rows.find((row) => row.threadId && botThreadKey(row) === ref.threadId);
    if (!owner?.threadId) {
      setUi({ mode: "threads", threadId: ref.threadId, nativeAgent: null });
      return;
    }
    setBotDiffThreadId(owner.threadId);
    setUi({ mode: "bots", botId: owner.botId, splitThreadId: null, panelThreadId: null, panelOpen: true });
    openOverlay();
  });
  // A ref callback runs before the effects that replay a queued deep link, which may ask for the host.
  const installPanelHost = useStableCallback((node: HTMLDivElement | null) =>
    node ? installRightPanelHost({ panelRef, reveal, view, openThread }) : undefined);
  /** The Agents tab of the bot's panel: an agent with a thread opens as a worker does, a native one in thread view. */
  const botAgentsSurface = (key: string | undefined, revision: number | undefined, sourceThreadId: string | undefined) => {
    const threadId = sourceThreadId ?? botPanelThreadId;
    const openWorker = (id: string) => setUi({ splitThreadId: null, panelThreadId: id, panelOpen: true });
    return threadId === null ? null : (
      <Suspense fallback={null}>
        <LazyAgentsPanel key={threadId} threadId={threadId} client={client} selectedAgentKey={key} selectionRevision={revision} onOpenThread={openWorker}
          onOpenAgent={(agent) => agent.childThreadId ? openWorker(agent.viewThreadId ?? agent.childThreadId) : setUi({ mode: "threads", threadId, nativeAgent: { parentThreadId: agent.parentThreadId, key: agent.key } })} />
      </Suspense>
    );
  };
  return { showBotThreadPanel, installPanelHost, botAgentsSurface };
}
