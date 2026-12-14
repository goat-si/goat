import { getCommandPaletteOpener } from "../commandPaletteBus.ts";
import type { CommandPaletteActionItem } from "../components/CommandPalette.logic.ts";
import { webT } from "../i18n/index.ts";
import { PersistenceIcon } from "../providers/PersistenceToggle.tsx";
import { persistenceTarget } from "../ui-state/persistenceTarget.ts";

export function persistencePaletteItems(): CommandPaletteActionItem[] {
  if (typeof document === "undefined") return [];
  const opener = getCommandPaletteOpener() ?? document.activeElement;
  const button = persistenceTarget(opener);
  if (!button) return [];
  const checked = button.getAttribute("aria-pressed") === "true";
  const title = webT("thread.persistence.mode");
  return [{
    kind: "action",
    value: "action:thread-persistence",
    title,
    checked,
    searchTerms: [title, "persistence"],
    icon: <PersistenceIcon />,
    run: async () => {
      if (persistenceTarget(opener) === button && (button.getAttribute("aria-pressed") === "true") === checked) button.click();
    },
  }];
}
