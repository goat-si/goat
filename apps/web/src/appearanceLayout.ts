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

export interface ResolvedLayout {
  readonly composerStyle: ComposerStyleSlot;
  readonly toolbarDensity: ToolbarDensitySlot;
  readonly cornerRadius: CornerRadiusSlot;
  readonly sidebarStyle: SidebarStyleSlot;
  readonly chatWidth: ChatWidthSlot;
  readonly hidden: ReadonlyArray<HideableAccessory>;
}

export const DEFAULT_LAYOUT: ResolvedLayout = {
  composerStyle: "floating",
  toolbarDensity: "default",
  cornerRadius: "default",
  sidebarStyle: "default",
  chatWidth: "standard",
  hidden: [],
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
}
