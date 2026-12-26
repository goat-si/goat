import type { ReactNode } from "react";
import type { BotRowData } from "../host/store.ts";
import { pin, unpin, type UiState } from "../ui-state/uiState.ts";
import { useBotManagementController, type BotManagementController } from "../bot-home/BotManagementMenu.tsx";
import { SETTINGS_BOTS_CHANNELS_PATH } from "../settings/SettingsMode.tsx";

type SetUi = (patch: Partial<UiState> | ((state: UiState) => Partial<UiState>)) => void;

export function useWorkspaceBotManagement({
  bot,
  selectedBotId,
  main,
  rows,
  ui,
  setUi,
  closeRightPanel,
  closeSidebar,
}: {
  readonly bot: BotRowData | null;
    readonly selectedBotId: string | null;
  readonly main: BotRowData | null;
  readonly rows: readonly BotRowData[];
  readonly ui: UiState;
  readonly setUi: SetUi;
  readonly closeRightPanel: () => void;
  readonly closeSidebar: () => void;
}): { readonly controller: BotManagementController; readonly headerManagement: ReactNode } {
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
    const fallback = main?.botId ?? rows.find((row) => row.role === "main" && row.botId !== deletedId)?.botId ?? "main";
    closeRightPanel();
    setUi({ mode: "bots", botId: fallback, panelThreadId: null, splitThreadId: null, panelOpen: false });
  };
  const controller = useBotManagementController({ onOpenSettings: openSettings, onDeleted });
  const headerManagement = bot
    ? controller.triggerFor(
        bot,
        ui.pinned.includes(bot.botId),
        () => setUi((state) => state.pinned.includes(bot.botId) ? unpin(state, bot.botId) : pin(state, bot.botId)),
        "goat2-chrome-btn",
      ).moreButton
    : null;
  return { controller, headerManagement };
}
