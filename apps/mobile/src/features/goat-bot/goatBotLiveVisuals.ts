import { splitLiveVisualBlocks } from "../threads/liveVisualBlocks";

/**
 * Whether bot text holds a live visual (a fenced `live-html` page or `chart-json` chart, the goat-viz kit the
 * host teaches agents, instructions.rs "Inline Live Visuals"). Such a bubble takes the chat's width and never folds,
 * so the visual is never squeezed or cut.
 */
export function hasGoatBotLiveVisual(text: string): boolean {
  return splitLiveVisualBlocks(text).some((segment) => segment.kind !== "markdown");
}
