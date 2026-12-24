// Command palette entries for the sidebar's top-level sections (#7001). A partly folded list offers both directions; the
// shortcut shows on the one it runs, which is also what the sections header's button does. Nothing is offered while the
// sections are not on screen.
import "../i18n/groups/orchestration.ts";
import { ChevronsDownUpIcon, ChevronsUpDownIcon } from "../components/solar";
import { ITEM_ICON_CLASS, type CommandPaletteActionItem } from "../components/CommandPalette.logic";
import { webT } from "../i18n/index.ts";
import { changeTopSections, readTopSections } from "../sidebar/topSections.ts";
import { topSectionsToggle } from "../ui-state/sidebarJump.ts";

export function topSectionPaletteItems(): CommandPaletteActionItem[] {
  if (typeof document === "undefined" || !topSectionsToggle(document)) return [];
  const { sections } = readTopSections();
  const anyOpen = sections.some((section) => !section.collapsed);
  const items: CommandPaletteActionItem[] = [];
  if (anyOpen) {
    items.push({
      kind: "action",
      value: "action:collapse-all-sections",
      searchTerms: ["collapse", "fold", "close", "all", "sections", "sidebar"],
      title: webT("orchestration.sections.collapseAll"),
      icon: <ChevronsDownUpIcon className={ITEM_ICON_CLASS} />,
      shortcutCommand: "sidebar.toggleSections",
      run: async () => changeTopSections({ type: "collapseAll", collapsed: true }),
    });
  }
  if (sections.some((section) => section.collapsed)) {
    items.push({
      kind: "action",
      value: "action:expand-all-sections",
      searchTerms: ["expand", "unfold", "open", "all", "sections", "sidebar"],
      title: webT("orchestration.sections.expandAll"),
      icon: <ChevronsUpDownIcon className={ITEM_ICON_CLASS} />,
      ...(anyOpen ? {} : { shortcutCommand: "sidebar.toggleSections" as const }),
      run: async () => changeTopSections({ type: "collapseAll", collapsed: false }),
    });
  }
  return items;
}
