/**
 * Theme payload for the native feed: existing GOAT 2 mobile colors and type sizes, already resolved by
 * the caller (colors through `themeColorToNativeColor`, sizes through `resolveMarkdownFontSizes`).
 */

/** Feed color role -> mobile theme variable (`apps/mobile/generated-uniwind-themes.css`). */
export const FEED_THEME_COLOR_VARIABLES = {
  canvas: "--color-thread-canvas",
  foreground: "--color-foreground",
  foregroundSecondary: "--color-foreground-secondary",
  foregroundMuted: "--color-foreground-muted",
  iconSubtle: "--color-icon-subtle",
  border: "--color-border",
  borderSubtle: "--color-border-subtle",
  separator: "--color-separator",
  card: "--color-card",
  userBubble: "--color-user-bubble",
  userBubbleForeground: "--color-user-bubble-foreground",
  userBubbleForegroundMuted: "--color-user-bubble-foreground-muted",
  mdBody: "--color-md-body",
  mdStrong: "--color-md-strong",
  mdLink: "--color-md-link",
  mdBlockquoteBorder: "--color-md-blockquote-border",
  mdBlockquoteBg: "--color-md-blockquote-bg",
  mdCodeBg: "--color-md-code-bg",
  mdCodeText: "--color-md-code-text",
  mdHr: "--color-md-hr",
  danger: "--color-danger-foreground",
  warning: "--color-warning-foreground",
  attentionSurface: "--color-attention-surface",
} as const;

export type FeedColorRole = keyof typeof FEED_THEME_COLOR_VARIABLES;

/** Status dot colors (the adaptive sky / emerald / rose roles the RN feed uses for subagents). */
export interface FeedStatusColors {
  readonly running: string;
  readonly done: string;
  readonly failed: string;
}

export interface FeedTextStyle {
  readonly fontSize: number;
  readonly lineHeight: number;
}

export interface FeedTypography {
  readonly body: FeedTextStyle;
  readonly small: FeedTextStyle;
  /** h1..h6 font sizes. */
  readonly headings: readonly [number, number, number, number, number, number];
  readonly code: FeedTextStyle;
}

export interface GoatThreadFeedTheme {
  readonly mathRenderingEnabled?: boolean;
  readonly scheme: "light" | "dark";
  readonly colors: Readonly<Record<FeedColorRole, string>> & {
    readonly statusRunning: string;
    readonly statusDone: string;
    readonly statusFailed: string;
  };
  readonly typography: FeedTypography;
}

/** The subset of `resolveMarkdownFontSizes` the feed reads. */
export interface MarkdownFontSizes {
  readonly s: number;
  readonly m: number;
  readonly h1: number;
  readonly h2: number;
  readonly h3: number;
  readonly h4: number;
  readonly h5: number;
  readonly h6: number;
  readonly bodyLineHeight: number;
  readonly codeBlockFontSize: number;
  readonly codeBlockLineHeight: number;
}

export function feedTypographyFromMarkdownSizes(sizes: MarkdownFontSizes): FeedTypography {
  return {
    body: { fontSize: sizes.m, lineHeight: sizes.bodyLineHeight },
    small: { fontSize: sizes.s, lineHeight: sizes.s + 5 },
    headings: [sizes.h1, sizes.h2, sizes.h3, sizes.h4, sizes.h5, sizes.h6],
    code: { fontSize: sizes.codeBlockFontSize, lineHeight: sizes.codeBlockLineHeight },
  };
}

const HEX_COLOR = /^#(?:[0-9a-f]{6}|[0-9a-f]{8})$/i;
const RGB_COLOR =
  /^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*(?:,\s*(\d+(?:\.\d+)?|\.\d+)\s*)?\)$/i;

/** sRGB channels 0..1 and alpha, or null for anything the native side would have to guess at. */
export function parseFeedColor(value: string): readonly [number, number, number, number] | null {
  if (HEX_COLOR.test(value)) {
    const hex = value.slice(1);
    const channel = (at: number) => Number.parseInt(hex.slice(at, at + 2), 16) / 255;
    return [channel(0), channel(2), channel(4), hex.length === 8 ? channel(6) : 1];
  }
  const match = RGB_COLOR.exec(value);
  if (!match) return null;
  const channels = [match[1], match[2], match[3]].map(Number);
  const alpha = match[4] === undefined ? 1 : Number(match[4]);
  if (channels.some((channel) => channel > 255) || alpha > 1) return null;
  return [channels[0]! / 255, channels[1]! / 255, channels[2]! / 255, alpha];
}

export type FeedThemeResult =
  | { readonly ok: true; readonly theme: GoatThreadFeedTheme }
  | { readonly ok: false; readonly missing: ReadonlyArray<string>; readonly invalid: ReadonlyArray<string> };

export function threadFeedThemeFromVariables(
  variables: Readonly<Record<string, string | undefined>>,
  status: FeedStatusColors,
  typography: FeedTypography,
): FeedThemeResult {
  const missing: string[] = [];
  const invalid: string[] = [];
  const colors: Partial<Record<FeedColorRole, string>> = {};
  for (const [role, variable] of Object.entries(FEED_THEME_COLOR_VARIABLES) as [FeedColorRole, string][]) {
    const value = variables[variable];
    if (value === undefined) missing.push(variable);
    else if (parseFeedColor(value) === null) invalid.push(variable);
    else colors[role] = value;
  }
  for (const [name, value] of Object.entries(status)) {
    if (parseFeedColor(value) === null) invalid.push("status." + name);
  }
  if (missing.length > 0 || invalid.length > 0) return { ok: false, missing, invalid };
  const canvas = parseFeedColor(colors.canvas!)!;
  const luminance = 0.2126 * canvas[0] + 0.7152 * canvas[1] + 0.0722 * canvas[2];
  return {
    ok: true,
    theme: {
      scheme: luminance < 0.5 ? "dark" : "light",
      colors: {
        ...(colors as Record<FeedColorRole, string>),
        statusRunning: status.running,
        statusDone: status.done,
        statusFailed: status.failed,
      },
      typography,
    },
  };
}
