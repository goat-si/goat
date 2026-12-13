// Command palette entry for Cmd+K inline Diff opening (PRD Part 6).
import type { ScopedThreadRef } from "@goat2/contracts";
import { FileSearchIcon } from "../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../components/CommandPalette.logic";
import { webT } from "../i18n/index.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";

export function diffPaletteItems(routeThreadRef: ScopedThreadRef | null): CommandPaletteActionItem[] {
  if (!routeThreadRef) return [];
  return [
    {
      kind: "action",
      value: "action:open-inline-diff",
      title: webT("search.palette.openInlineDiff"),
      searchTerms: ["diff", "inline", "changes", "review", "patch", "git"],
      icon: <FileSearchIcon className={ITEM_ICON_CLASS} />,
      run: async () => {
        useRightPanelStore.getState().open(routeThreadRef, "diff");
      },
    },
  ];
}
