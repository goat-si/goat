// Applies the agent-owned appearance layout slots (host `ClientAppearanceSettings.layout`, set by
// `appearance.theme_set` `layout`) as root data attributes that GOAT's own stylesheet reads
// (index.css "Appearance layout slots"). Agent CSS never hides or moves UI; these attributes do the
// structural part, and only for the allowlisted values. Unknown values read as the default.
import type { AppearanceLayoutSlots } from "@goat2/contracts-rs";

export type ComposerStyleSlot = "floating" | "docked" | "minimal";
export type ToolbarDensitySlot = "compact" | "default" | "comfortable";
export type CornerRadiusSlot = "sharp" | "default" | "soft";
export type SidebarStyleSlot = "default" | "compact";
export type ChatWidthSlot = "narrow" | "standard" | "wide";
export type HideableAccessory = "attach" | "voice" | "contextStrip";
export type SidebarRowLayoutSlot = "slim" | "compact" | "card";
export type ComposerLayoutSlot = "stacked" | "inline" | "compact-bar";

/** Agent typography after checks: CSS font stacks (quoted local name first, then the preset), and a size scale. */
export interface ResolvedTypography {
  /** A font-family list to put before GOAT's default interface stack, or null for the default. */
  readonly ui: string | null;
  /** A font-family list to put before GOAT's default code stack, or null for the default. */
  readonly mono: string | null;
  /** Multiplies the person's text sizes; 1 = unchanged. */
  readonly scale: number;
  /** Local family names the agent asked for (for the "not installed" hint). */
  readonly localNames: ReadonlyArray<string>;
}

export interface ResolvedLayout {
  readonly composerStyle: ComposerStyleSlot;
  readonly toolbarDensity: ToolbarDensitySlot;
  readonly cornerRadius: CornerRadiusSlot;
  readonly sidebarStyle: SidebarStyleSlot;
  readonly chatWidth: ChatWidthSlot;
  readonly hidden: ReadonlyArray<HideableAccessory>;
  /** null: the person's own sidebar row setting. */
  readonly sidebarRowLayout: SidebarRowLayoutSlot | null;
  readonly composerLayout: ComposerLayoutSlot;
  readonly typography: ResolvedTypography;
}

export const DEFAULT_TYPOGRAPHY: ResolvedTypography = { ui: null, mono: null, scale: 1, localNames: [] };

// Allowlisted families installed on the device. Never a URL or @font-face: a missing family falls back to the default
// stack that always follows these.
const UI_FONT_STACKS: Readonly<Record<string, string | null>> = {
  system: null,
  pretendard: '"Pretendard Variable", Pretendard',
  inter: '"Inter Variable", Inter',
  serif: 'ui-serif, Georgia, "Times New Roman", serif',
  mono: 'ui-monospace, "SF Mono", Menlo, monospace',
};
const MONO_FONT_STACKS: Readonly<Record<string, string | null>> = {
  system: null,
  jetbrains: '"JetBrains Mono"',
  "sf-mono": '"SF Mono", SFMono-Regular',
  "geist-mono": '"Geist Mono"',
};
export const MIN_FONT_SCALE = 0.9;
export const MAX_FONT_SCALE = 1.15;
const LOCAL_FONT_FAMILY = /^[\p{L}\p{N} ._-]{1,64}$/u;

/**
 * A local font family name as the host checks it (goat2-host-kit appearance_layout.rs valid_font_family): Unicode
 * letters or digits, spaces, '-', '_', '.', at most 64 characters. Anything else (quotes, ';', braces, '\\', newlines,
 * '/*', url(, @import) is null, so a name can never leave the quoted CSS string it is rendered in.
 */
export function sanitizeLocalFontFamily(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const name = raw.trim();
  return LOCAL_FONT_FAMILY.test(name) ? name : null;
}

function familyList(localName: string | null, preset: string | null): string | null {
  const parts = [localName === null ? null : `"${localName}"`, preset].filter((p): p is string => p !== null);
  return parts.length > 0 ? parts.join(", ") : null;
}

export function resolveTypography(raw: unknown): ResolvedTypography {
  if (!raw || typeof raw !== "object") return DEFAULT_TYPOGRAPHY;
  const t = raw as Record<string, unknown>;
  const uiName = sanitizeLocalFontFamily(t["uiFontFamily"]);
  const monoName = sanitizeLocalFontFamily(t["monoFontFamily"]);
  const uiPreset = typeof t["uiFont"] === "string" ? (UI_FONT_STACKS[t["uiFont"]] ?? null) : null;
  const monoPreset = typeof t["monoFont"] === "string" ? (MONO_FONT_STACKS[t["monoFont"]] ?? null) : null;
  const rawScale = typeof t["fontScale"] === "number" && Number.isFinite(t["fontScale"]) ? t["fontScale"] : 1;
  return {
    ui: familyList(uiName, uiPreset),
    mono: familyList(monoName, monoPreset),
    scale: Math.min(MAX_FONT_SCALE, Math.max(MIN_FONT_SCALE, rawScale)),
    localNames: [uiName, monoName].filter((n): n is string => n !== null),
  };
}

export const DEFAULT_LAYOUT: ResolvedLayout = {
  composerStyle: "floating",
  toolbarDensity: "default",
  cornerRadius: "default",
  sidebarStyle: "default",
  chatWidth: "standard",
  hidden: [],
  sidebarRowLayout: null,
  composerLayout: "stacked",
  typography: DEFAULT_TYPOGRAPHY,
};

const HIDEABLE: ReadonlyArray<HideableAccessory> = ["attach", "voice", "contextStrip"];

function pick<T extends string>(value: unknown, allowed: ReadonlyArray<T>, fallback: T): T {
  return typeof value === "string" && (allowed as ReadonlyArray<string>).includes(value) ? (value as T) : fallback;
}

/** Reads a host layout (any shape) into a complete layout; anything unknown is the default. */
export function resolveLayout(raw: AppearanceLayoutSlots | null | undefined): ResolvedLayout {
  if (!raw || typeof raw !== "object") return DEFAULT_LAYOUT;
  const visibility = raw.toolbarVisibility && typeof raw.toolbarVisibility === "object" ? raw.toolbarVisibility : {};
  return {
    composerStyle: pick(raw.composerStyle, ["floating", "docked", "minimal"], "floating"),
    toolbarDensity: pick(raw.toolbarDensity, ["compact", "default", "comfortable"], "default"),
    cornerRadius: pick(raw.cornerRadius, ["sharp", "default", "soft"], "default"),
    sidebarStyle: pick(raw.sidebarStyle, ["default", "compact"], "default"),
    chatWidth: pick(raw.chatWidth, ["narrow", "standard", "wide"], "standard"),
    hidden: HIDEABLE.filter((key) => (visibility as Record<string, unknown>)[key] === false),
    sidebarRowLayout:
      raw.sidebarRowLayout === "slim" || raw.sidebarRowLayout === "compact" || raw.sidebarRowLayout === "card"
        ? raw.sidebarRowLayout
        : null,
    composerLayout: pick(raw.composerLayout, ["stacked", "inline", "compact-bar"], "stacked"),
    typography: resolveTypography(raw.typography),
  };
}

export type PersonChatWidth = "comfortable" | "wide" | "full";

/**
 * The `data-chat-width` value: the person's own Chat width setting wins when they changed it; otherwise the
 * layout's narrow / wide applies. null = the default width (attribute removed).
 */
export function resolveChatWidthAttribute(person: PersonChatWidth, layout: ChatWidthSlot): "narrow" | "wide" | "full" | null {
  if (person !== "comfortable") return person;
  if (layout === "narrow" || layout === "wide") return layout;
  return null;
}

function setOrRemove(root: HTMLElement, name: string, value: string | null): void {
  if (value === null) root.removeAttribute(name);
  else root.setAttribute(name, value);
}

/** Writes the layout attributes on <html> (non-default values only). */
export function applyLayoutToDom(layout: ResolvedLayout, root: HTMLElement | null = typeof document === "undefined" ? null : document.documentElement): void {
  if (!root) return;
  setOrRemove(root, "data-composer-style", layout.composerStyle === "floating" ? null : layout.composerStyle);
  setOrRemove(root, "data-toolbar-density", layout.toolbarDensity === "default" ? null : layout.toolbarDensity);
  setOrRemove(root, "data-corner-radius", layout.cornerRadius === "default" ? null : layout.cornerRadius);
  setOrRemove(root, "data-sidebar-style", layout.sidebarStyle === "default" ? null : layout.sidebarStyle);
  setOrRemove(root, "data-toolbar-hidden", layout.hidden.length > 0 ? layout.hidden.join(" ") : null);
  setOrRemove(root, "data-composer-layout", layout.composerLayout === "stacked" ? null : layout.composerLayout);
}

/**
 * The interface and code font lists the app uses: the person's own font (Settings > Appearance > Typography) wins;
 * otherwise the agent's typography; otherwise empty (GOAT's default stack). Same shape as the person's setting, so it
 * goes through the same applier.
 */
export function resolveFontPreference(person: string, agent: string | null): string {
  return person.trim().length > 0 ? person : (agent ?? "");
}

/** The person's own size times the agent's scale, rounded to a tenth of a pixel. */
export function scaledFontSize(personPx: number, scale: number): number {
  return Math.round(personPx * scale * 10) / 10;
}
