// Seam (G20) for v1 apps/web/src/components/settings/ThemePreviewCircles.tsx @916b5ccc1b2 without culori.
import { cn } from "../../../lib/utils";
import {
  getThemeColorsForMode,
  getThemeModes,
  type ThemeAppearance,
  type ThemeDefinition,
} from "../../../themePalette";

type ThemePreviewRole =
  | "sidebar"
  | "canvas"
  | "surface"
  | "accentSurface"
  | "accent"
  | "messageSurface"
  | "messageAction";

export type ThemeCardPreviewColors = Readonly<Record<ThemePreviewRole, string>>;

export type ThemeCardDefinition = {
  readonly id: string;
  readonly label: string;
  readonly previews: ReadonlyArray<{
    readonly mode: ThemeAppearance;
    readonly colors: ThemeCardPreviewColors;
  }>;
};

const STANDARD_THEME_PREVIEW_COLORS: Record<ThemeAppearance, ThemeCardPreviewColors> = {
  light: {
    sidebar: "#fafafa",
    canvas: "#ffffff",
    surface: "#ffffff",
    accentSurface: "#f4f4f5",
    accent: "#18181b",
    messageSurface: "#e4e4e7",
    messageAction: "#3b82f6",
  },
  dark: {
    sidebar: "#0f0f10",
    canvas: "#141416",
    surface: "#121212",
    accentSurface: "#27272a",
    accent: "#fafafa",
    messageSurface: "#27272a",
    messageAction: "#60a5fa",
  },
};

export const STANDARD_THEME_CARDS: ReadonlyArray<ThemeCardDefinition> = [
  {
    id: "default",
    label: "GOAT",
    previews: (["light", "dark"] as const).map((mode) => ({
      mode,
      colors: STANDARD_THEME_PREVIEW_COLORS[mode],
    })),
  },
];

export function getThemeCardDefinition(theme: ThemeDefinition): ThemeCardDefinition {
  return {
    id: theme.id,
    label: theme.label,
    previews: getThemeModes(theme).map((mode) => {
      const colors = getThemeColorsForMode(theme, mode) ?? theme.colors;
      return {
        mode,
        colors: {
          sidebar: colors.sidebar,
          canvas: colors.canvas,
          surface: colors.surface,
          accentSurface: colors.accentSurface,
          accent: colors.accent,
          messageSurface: colors.messageSurface,
          messageAction: colors.messageAction,
        },
      };
    }),
  };
}

export function ThemePreviewCircle({
  colors,
  mode,
  className,
}: {
  colors: ThemeCardPreviewColors;
  mode: ThemeAppearance;
  className?: string;
}) {
  return (
    <span
      aria-hidden
      className={cn(
        "relative block size-14 shrink-0 overflow-hidden rounded-full border-2 border-background",
        className,
      )}
      style={{
        backgroundColor: colors.canvas,
        backgroundImage: `radial-gradient(circle at 28% 28%, ${colors.accent} 0%, transparent 65%), radial-gradient(circle at 75% 75%, ${colors.messageAction} 0%, transparent 65%)`,
        boxShadow:
          mode === "dark"
            ? "inset 0 0 0 1px rgb(255 255 255 / 0.14), 0 1px 2px rgb(0 0 0 / 0.18)"
            : "inset 0 0 0 1px rgb(0 0 0 / 0.10), 0 1px 2px rgb(0 0 0 / 0.08)",
      }}
    />
  );
}
