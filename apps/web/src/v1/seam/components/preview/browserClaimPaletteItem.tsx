// Seam (G20 / FA-P1-2) for v1 apps/web/src/components/preview/browserClaimPaletteItem.tsx @916b5ccc1b2:
// Enables opening/focusing the thread's built-in browser surface when GOAT 2's desktop preview runtime
// is active, while staying honestly disabled in plain web-only mode.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { MonitorIcon } from "../../../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../../../components/CommandPalette.logic";
import { webT } from "../../../../i18n/index.ts";
import { useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";
import { currentPalettePort } from "../../goat2/palette/palettePort";
import { readGoat2PreviewBridge } from "./previewBridge";

export function browserClaimPaletteItem(): CommandPaletteActionItem {
  const browserRuntimeAvailable = readGoat2PreviewBridge() !== null;
  if (!browserRuntimeAvailable) {
    return {
      kind: "action",
      value: "action:browser-claim",
      searchTerms: ["browser", "tab", "claim"],
      title: webT("preview.claimTabTitle"),
      description: webT("preview.notAvailableYet"),
      disabled: true,
      icon: <MonitorIcon className={ITEM_ICON_CLASS} />,
      run: async () => {},
    };
  }

  return {
    kind: "action",
    value: "action:browser-claim",
    searchTerms: ["browser", "tab", "claim"],
    title: webT("preview.claimTabTitle"),
    icon: <MonitorIcon className={ITEM_ICON_CLASS} />,
    run: async () => {
      if (readGoat2PreviewBridge() === null) return;
      const activeThreadId = currentPalettePort()?.activeThreadId ?? null;
      const ref = scopeThreadRef(
        GOAT2_ENVIRONMENT_ID,
        ThreadId.make(activeThreadId ?? "goat2-new-thread"),
      );
      useRightPanelStore.getState().open(ref, "preview");
    },
  };
}
