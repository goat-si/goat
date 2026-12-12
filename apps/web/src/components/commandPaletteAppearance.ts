// The palette's appearance modes and theme-save failure toast, which the always-mounted palette shell
// (CommandPalette.tsx) uses for its shortcut; the theme picker items stay in CommandPaletteThemeItems.tsx with the open
// palette's chunk (P14-4a).
import { MonitorIcon, MoonIcon, SunIcon } from "~/components/solar";
import { stackedThreadToast, toastManager } from "./ui/toast";

export const APPEARANCE_OPTIONS = [
  { mode: "system", label: "System", icon: MonitorIcon },
  { mode: "light", label: "Light", icon: SunIcon },
  { mode: "dark", label: "Dark", icon: MoonIcon },
] as const;

export function notifyThemeSaveFailure(): void {
  toastManager.add(
    stackedThreadToast({
      type: "error",
      title: "Couldn't save theme selection",
      description: "Try again.",
    }),
  );
}

