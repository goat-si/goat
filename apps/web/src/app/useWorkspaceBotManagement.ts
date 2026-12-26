import { useRef, type ReactNode } from "react";
import type { BotRowData } from "../host/store.ts";
import { useClient } from "../host/HostProvider.tsx";
import { pinBot, unpinBot } from "../bot-home/botPins.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { useBotManagementController, type BotManagementController } from "../bot-home/BotManagementMenu.tsx";
import { SETTINGS_BOTS_CHANNELS_PATH } from "../settings/SettingsMode.tsx";

type SetUi = (patch: Partial<UiState> | ((state: UiState) => Partial<UiState>)) => void;

export function useWorkspaceBotManagement({
  bot,
  selectedBotId,
  main,
  rows,
  setUi,
  closeRightPanel,
  closeSidebar,
}: {
  readonly bot: BotRowData | null;
  readonly selectedBotId: string | null;
  readonly main: BotRowData | null;
  readonly rows: readonly BotRowData[];
  readonly setUi: SetUi;
  readonly closeRightPanel: () => void;
  readonly closeSidebar: () => void;
}): { readonly controller: BotManagementController; readonly headerManagement: ReactNode } {
  const client = useClient();
  const returnToAfterArchive = useRef<string | null>(null);
  const mainId = () => main?.botId ?? rows.find((row) => row.role === "main")?.botId ?? "main";
  const openSettings = (target: BotRowData) => {
    closeRightPanel();
    closeSidebar();
    const machineId = target.card?.machine?.nodeId ?? target.avatarMachineId;
    setUi((state) => ({
      mode: "settings",
      settingsPath: SETTINGS_BOTS_CHANNELS_PATH,
      settingsSearch: { botId: target.botId, ...(machineId ? { scopeMachine: machineId } : {}) },
      returnTo: state.mode === "bots" ? { botId: target.botId } : state.returnTo ?? null,
    }));
  };
  const onDeleted = (deletedId: string) => {
    if (selectedBotId !== deletedId) return;
    returnToAfterArchive.current = null;
    const fallback = mainId();
    closeRightPanel();
    setUi({ mode: "bots", botId: fallback, panelThreadId: null, splitThreadId: null, panelOpen: false });
  };
  const onArchived = (archivedId: string) => {
    if (selectedBotId !== archivedId) return;
    returnToAfterArchive.current = archivedId;
    closeRightPanel();
    setUi({ mode: "bots", botId: mainId(), panelThreadId: null, splitThreadId: null, panelOpen: false });
  };
  const onRestored = (restoredId: string) => {
    if (returnToAfterArchive.current !== restoredId) return;
    returnToAfterArchive.current = null;
    setUi({ mode: "bots", botId: restoredId, panelThreadId: null });
  };
  const controller = useBotManagementController({ onOpenSettings: openSettings, onDeleted, onArchived, onRestored });
  const headerPinned = Boolean(bot?.card?.pinnedAt);
  const headerManagement = bot
    ? controller.triggerFor(
        bot,
        headerPinned,
        () => void (headerPinned ? unpinBot(client, rows, bot.botId) : pinBot(client, rows, bot.botId)),
        "goat2-chrome-btn",
        { allowPin: bot.role !== "main" && bot.card !== null },
      ).moreButton
    : null;
  return { controller, headerManagement };
}
