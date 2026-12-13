// Command palette entry for macOS Point and Ask SnapShot capture (PRD Part 6).
import { SnapShotIcon } from "../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../components/CommandPalette.logic";
import {
  captureDesktopSnapShot,
  getDesktopSnapShotPlatformInfo,
  handleIncomingSnapShotEvent,
} from "../desktop/snapShot.ts";
import { webT } from "../i18n/index.ts";

export function snapShotPaletteItems(): CommandPaletteActionItem[] {
  const platform = getDesktopSnapShotPlatformInfo();
  if (!platform.supported) return [];
  return [
    {
      kind: "action",
      value: "action:point-and-ask-snapshot",
      title: webT("search.palette.pointAndAsk"),
      searchTerms: ["point", "ask", "snapshot", "screenshot", "capture", "screen"],
      icon: <SnapShotIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        const result = await captureDesktopSnapShot({ mode: "interactive", includeContext: false });
        if (result.ok) {
          handleIncomingSnapShotEvent({ type: "captured", source: "shortcut", result });
        }
      },
    },
  ];
}
