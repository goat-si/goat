import { goatBotAvatarEmoji } from "@goat/client-runtime/goatBot";

/**
 * GOAT 2 keeps a face's shape where v1 kept an emoji, and the v1 bot profile hands that shape over
 * as the avatar: the host makes the main bot with "goat" and other bots with "circle". Those names
 * are no picture: the bot keeps its drawn face, a member its initial. Any other text a person chose,
 * a lowercase word included, stays the picture. The names are packages/bot-face/src/shapes.ts's
 * SHAPES and the host's own defaults (crates/goat2-host-core/src/bot/registry.rs).
 */
const FACE_SHAPE_NAMES: ReadonlySet<string> = new Set([
  "goat",
  "circle",
  "square",
  "round",
  "squircle",
  "bean",
  "pebble",
  "hex",
  "tri",
  "cloud",
  "flower",
  "drop",
  "diamond",
  "shield",
  "tall",
]);

/** The bot's chosen picture (an emoji, an initial), or null when it shows its drawn face. */
export function goatBotPicture(avatar: string | null | undefined): string | null {
  const picture = goatBotAvatarEmoji(avatar);
  return picture === null || FACE_SHAPE_NAMES.has(picture) ? null : picture;
}

type Segmenter = { segment: (text: string) => Iterable<unknown> };
const segmenter = (() => {
  const Constructor = (Intl as { Segmenter?: new (locale?: string, options?: object) => Segmenter })
    .Segmenter;
  return Constructor ? new Constructor(undefined, { granularity: "grapheme" }) : null;
})();

/** What a person sees as one character: a flag or a family emoji counts once. */
function glyphCount(text: string) {
  return segmenter ? Array.from(segmenter.segment(text)).length : Array.from(text).length;
}

/** The share of the circle a picture may span, inside its ring and away from its curve. */
const INNER = 0.72;

/**
 * The picture's font size in a circle: one glyph at half the circle, as before; longer pictures
 * shrink until every glyph, each at most a font size wide, fits the circle's inner width.
 */
export function goatBotPictureFontSize(picture: string, circle: number) {
  return circle * Math.min(0.5, INNER / Math.max(1, glyphCount(picture)));
}
