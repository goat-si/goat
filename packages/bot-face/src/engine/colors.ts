// Parity-Pair: crates/goat2-client-core/src/mobile_ui_contracts/bot_colors.rs
// The bot palette and the one rule that reads a stored bot color. crates/goat2-client-core answers the same for iOS and
// Android (shared vectors: crates/goat2-client-core/tests/fixtures/bot-colors.json).

/** Every named color, in picker order. faceFromId picks by position, so the order is part of the contract. */
export const COLORS = {
  zinc: { label: "Zinc", hex: "#18181B" },
  slate: { label: "Slate", hex: "#5F6672" },
  stone: { label: "Stone", hex: "#8C8279" },
  clay: { label: "Clay", hex: "#B4644A" },
  ember: { label: "Ember", hex: "#E9782F" },
  wheat: { label: "Wheat", hex: "#D6A23F" },
  moss: { label: "Moss", hex: "#5C9A57" },
  glacier: { label: "Glacier", hex: "#3E9DA0" },
  goat: { label: "Goat", hex: "#1B4ED8" },
  dusk: { label: "Dusk", hex: "#7259D6" },
  heather: { label: "Heather", hex: "#BE5A97" },
} as const;
export type FaceColorKey = keyof typeof COLORS;

export const COLOR_IDS = Object.keys(COLORS) as readonly FaceColorKey[];

/** The main bot's color before the palette existed. It still means "no color chosen". */
const LEGACY_MAIN_HEX = "#0169CC";
const HEX_RE = /^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i;

/** A stored bot color as every client draws it. */
export interface ResolvedBotColor {
  /** The palette color this is, for the selected swatch. Null for a custom or unreadable color. */
  readonly paletteId: FaceColorKey | null;
  /** Always #RRGGBB in upper case. */
  readonly hex: string;
  /** No color was chosen: the GOAT head is drawn in the theme's own ink. Other shapes use `hex`. */
  readonly neutral: boolean;
  /** `fallback`: missing or unreadable, drawn as zinc. */
  readonly source: "palette" | "custom" | "fallback";
}

/** Resolves a stored bot color: a palette name or a hex, in any case. Anything else is zinc. */
export function resolveBotColor(color: string): ResolvedBotColor {
  const trimmed = color.trim();
  const name = trimmed.toLowerCase();
  const upper = trimmed.toUpperCase();
  const custom = !HEX_RE.test(trimmed) ? null : upper.length === 4 ? upper.replace(/[0-9A-F]/g, "$&$&") : upper;
  const paletteId = COLOR_IDS.find((id) => id === name || COLORS[id].hex === custom) ?? null;
  const hex = paletteId ? COLORS[paletteId].hex : (custom ?? COLORS.zinc.hex);
  return {
    paletteId,
    hex,
    neutral: name === "" || paletteId === "zinc" || hex === LEGACY_MAIN_HEX,
    source: paletteId ? "palette" : custom ? "custom" : "fallback",
  };
}
