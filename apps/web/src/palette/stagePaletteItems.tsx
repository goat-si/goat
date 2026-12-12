// Command palette entry for Stage Mode (Part 15 P15-4): Enter stage mode while the active thread has a live surface
// (the thread header's stage toggle is mounted), Exit stage mode while its stage is open; nothing otherwise.
import "../i18n/groups/stage.ts";
import { PresentationIcon } from "../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../components/CommandPalette.logic";
import { webT } from "../i18n/index.ts";
import { usePreviewSessionStack } from "../preview-sessions/previewSessionStackStore.ts";
import { currentPalettePort } from "./palettePort";

export function stagePaletteItems(): CommandPaletteActionItem[] {
  const threadId = currentPalettePort()?.activeThreadId ?? null;
  if (!threadId) return [];
  const { stage, stageAvailable } = usePreviewSessionStack.getState();
  const open = stage[threadId] === true;
  if (!open && stageAvailable[threadId] !== true) return [];
  return [
    {
      kind: "action",
      value: open ? "action:stage-exit" : "action:stage-enter",
      searchTerms: ["stage", "live", "screen", "computer use", "browser", "phone", "simulator"],
      title: webT(open ? "stage.exit" : "stage.paletteEnter"),
      icon: <PresentationIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        usePreviewSessionStack.getState().setStage(threadId, !open);
      },
    },
  ];
}
