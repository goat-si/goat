import type { ThemeColors } from "@goat2/shared/themePalettes";
import {
  createMobileThemeVariables,
  MOBILE_GOAT_DARK_THEME_COLORS,
  MOBILE_GOAT_LIGHT_THEME_COLORS,
  type MobileThemeAppearance,
  type MobileThemeVariables,
} from "./mobileTheme";

// Structural subsets of the host contract keep this mapper usable without a runtime dependency.
type HostAppearance = {
  readonly themeId?: string;
  readonly environmentTheme?: {
    readonly id: string;
    readonly appearance: string;
    readonly colors: Readonly<Record<string, string>>;
    readonly variants?: Partial<Record<MobileThemeAppearance, Readonly<Record<string, string>>>>;
  };
};
type Layout = {
  readonly composerStyle?: string;
  readonly cornerRadius?: string;
  readonly toolbarDensity?: string;
  readonly toolbarVisibility?: Readonly<Record<string, boolean>>;
};

// Structural mirrors of the host contract (@goat2/contracts-rs ClientAppearanceSettings and friends); mobile reads the
// wire value through these so it needs no runtime dependency on the generated package.
export type MobileThemeReview = {
  readonly generation: number;
  readonly snapshotId: string;
  readonly expiresAt: string;
  readonly applied: { readonly themeId?: string };
};
export type MobileHostAppearance = HostAppearance & {
  readonly layout?: Layout;
  readonly themeReview?: MobileThemeReview;
  readonly environmentTheme?: NonNullable<HostAppearance["environmentTheme"]> & { readonly label: string };
};
export type MobileThemeAction =
  | { readonly kind: "keep"; readonly generation: number }
  | { readonly kind: "revert"; readonly generation: number }
  | { readonly kind: "restore"; readonly snapshotId: string }
  | { readonly kind: "resetToDefault" };

// Restrict functional colors to numeric channels; never accept variables, nesting or CSS syntax.
function safeColor(value: unknown): value is string {
  if (typeof value !== "string") return false;
  const color = value.trim();
  return (
    /^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.test(color) ||
    /^(?:rgb|rgba|hsl|hsla|oklch)\(\s*[-+\d.%]+(?:[\s,\/]+[-+\d.%]+){2,3}\s*\)$/i.test(color)
  );
}

export function resolveHostThemeVariables(
  settings: HostAppearance | null,
  appearance: MobileThemeAppearance,
): MobileThemeVariables | null {
  const theme = settings?.environmentTheme;
  if (!theme || settings?.themeId !== theme.id) return null;
  const source =
    theme.variants?.[appearance] ?? (theme.appearance === appearance ? theme.colors : null);
  if (!source) return null;
  const colors: { -readonly [K in keyof ThemeColors]: ThemeColors[K] } = {
    ...(appearance === "dark" ? MOBILE_GOAT_DARK_THEME_COLORS : MOBILE_GOAT_LIGHT_THEME_COLORS),
  };
  for (const [role, value] of Object.entries(source)) {
    if (Object.hasOwn(colors, role) && safeColor(value))
      colors[role as keyof ThemeColors] = value.trim();
  }
  return createMobileThemeVariables(colors, appearance);
}

export function resolveMobileLayoutTokens(layout: Layout | undefined) {
  return {
    radiusScale: layout?.cornerRadius === "sharp" ? 0.5 : layout?.cornerRadius === "soft" ? 1.5 : 1,
    shadow: layout?.composerStyle !== "minimal",
    docked: layout?.composerStyle === "docked",
    controlGap:
      layout?.toolbarDensity === "compact" ? 4 : layout?.toolbarDensity === "comfortable" ? 12 : 8,
    hideAttach: layout?.toolbarVisibility?.attach === false,
    hideVoice: layout?.toolbarVisibility?.voice === false,
  };
}
