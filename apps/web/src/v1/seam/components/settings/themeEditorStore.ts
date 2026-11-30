// Seam (G20) for v1 apps/web/src/components/settings/themeEditorStore.ts @916b5ccc1b2:
// GOAT 2 does not ship the live theme editor drawer yet; toggling shows an honest toast.
import { toastManager } from "../../../components/ui/toast";

export function toggleThemeEditorForTheme(_input: {
  readonly theme: string;
  readonly themeHalves: unknown;
  readonly initialAppearance: "light" | "dark";
}): void {
  toastManager.add({
    type: "info",
    title: "Theme editor is not available yet",
    description: "Switch between System, Light, and Dark in Settings › Appearance.",
  });
}
