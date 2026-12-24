// The palette's appearance modes and theme-save failure toast, which the always-mounted palette shell
// (components/CommandPalette.tsx) uses for its shortcut; the theme picker items stay in components/CommandPaletteThemeItems.tsx with the open
// palette's chunk (P14-4a).
import { MonitorIcon, MoonIcon, SunIcon } from "~/components/solar";
import { stackedThreadToast, toastManager } from "./components/ui/toast";
import { webT } from "./i18n/index.ts";

export const APPEARANCE_OPTIONS = [
  { mode: "system", labelKey: "rail.account.themeSystem", icon: MonitorIcon },
  { mode: "light", labelKey: "search.palette.light", icon: SunIcon },
  { mode: "dark", labelKey: "rail.account.themeDark", icon: MoonIcon },
] as const;

export function notifyThemeSaveFailure(): void {
  toastManager.add(
    stackedThreadToast({
      type: "error",
      title: webT("search.palette.themeSaveFailed"),
      description: webT("pullRequestPanel.retryHint"),
    }),
  );
}

