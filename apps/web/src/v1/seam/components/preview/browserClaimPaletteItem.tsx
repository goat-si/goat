// Seam (G20) for v1 apps/web/src/components/preview/browserClaimPaletteItem.tsx @916b5ccc1b2:
// Browser tab claiming is not wired in GOAT 2 yet; rendered disabled with honest status.
import { MonitorIcon } from "../../../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../../../components/CommandPalette.logic";
import { webT } from "../../../../i18n/index.ts";

export function browserClaimPaletteItem(): CommandPaletteActionItem {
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
