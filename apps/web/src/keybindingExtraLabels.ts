// Seam helper translating GOAT 2-only keybinding command labels through the 9-locale web catalog,
// keeping apps/web/src/components/settings/useKeybindingDisplayLabel.ts free of outward imports
// and avoiding hundreds of redundant useSyncExternalStore subscriptions across keybinding rows.
import type { KeybindingCommand } from "@goat2/contracts";
import "./i18n/groups/orchestration.ts";
import { webT } from "./i18n/index.ts";

export function extraKeybindingLabel(command: KeybindingCommand): string | undefined {
  if (command === "settings.open") return webT("shortcuts.command.settingsOpen");
  if (command === "shortcuts.help") return webT("shortcuts.command.shortcutsHelp");
  if (command === "artifacts.open") return webT("shortcuts.command.artifactsOpen");
  if (command === "sidebar.toggleSections") return webT("orchestration.sections.toggleCommand");
  const railJump = /^rail\.jump\.([1-9])$/.exec(command);
  if (railJump) return webT("shortcuts.command.railJump", { number: railJump[1] ?? "" });
  return undefined;
}
