// Seam (G20 / FA-P1-2) for v1 apps/web/src/components/preview/browserClaimPaletteItem.tsx @916b5ccc1b2:
// Enables opening/focusing the thread's built-in browser surface when GOAT 2's desktop preview runtime
// is active, or when a web window is connected to its GOAT 2 host over WS (Track 6A-3: the Browser panel then shows
// the host's live browser view, V1BrowserTab). Disabled with no bridge and no connected host.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { MonitorIcon } from "../../../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../../../components/CommandPalette.logic";
import { webT } from "../../../../i18n/index.ts";
import { useRightPanelStore } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";
import { currentPalettePort } from "../../goat2/palette/palettePort";
import { readGoat2PreviewBridge } from "./previewBridge";

/** The desktop preview runtime is here, or this window's host is connected over WS. */
function browserPanelReachable(): boolean {
  return readGoat2PreviewBridge() !== null || currentPalettePort()?.connected === true;
}

export function browserClaimPaletteItem(): CommandPaletteActionItem {
  if (!browserPanelReachable()) {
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
      if (!browserPanelReachable()) return;
      const activeThreadId = currentPalettePort()?.activeThreadId ?? null;
      const ref = scopeThreadRef(
        GOAT2_ENVIRONMENT_ID,
        ThreadId.make(activeThreadId ?? "goat2-new-thread"),
      );
      useRightPanelStore.getState().open(ref, "preview");
    },
  };
}
