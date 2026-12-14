import { getCommandPaletteOpener } from "../commandPaletteBus.ts";
import type { CommandPaletteActionItem } from "../components/CommandPalette.logic.ts";
import { webT } from "../i18n/index.ts";
import { PersistenceIcon } from "../providers/PersistenceToggle.tsx";
import { persistenceTarget } from "../ui-state/persistenceTarget.ts";

export function persistencePaletteItems(): CommandPaletteActionItem[] {
  if (typeof document === "undefined") return [];
  const opener = getCommandPaletteOpener() ?? document.activeElement;
  const target = persistenceTarget(opener);
  if (!target) return [];
  const checked = target.choice.enabled;
  const title = webT("thread.persistence.mode");
  return [{
    kind: "action",
    value: "action:thread-persistence",
    title,
    checked,
    searchTerms: [title, "persistence"],
    icon: <PersistenceIcon />,
    run: async () => {
      const current = persistenceTarget(opener);
      if (current?.pane === target.pane && current.scope === target.scope && current.choice.enabled === checked) {
        current.choice.toggle();
      }
    },
  }];
}
