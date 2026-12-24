// Loaded with the terminal font, independent of the drawer's initial JS.
import { TerminalPredictiveEcho } from "@goat2/client";

export { GhosttyTerminalCore } from "./core";
export { CursorOverlay } from "./cursorOverlay";
export { ImageLayer } from "./imageLayer";
export { OutputPacer } from "./outputPacer";
export { composePreedit } from "./preeditRow";
export { measureGhosttyCell, terminalGridSize } from "./renderer";
export { ResizeVeil } from "./resizeVeil";
export { isSameTerminalLink, terminalLinkAtCell } from "./surfaceLinks";
export { terminalGridCellAt } from "./terminalGridCellAt";
export { TerminalRenderer } from "./webglRenderer";

/** The predicted-echo layer over the cursor cell (Perf-R6c), styled like the IME preedit but without its underline. */
export function createPredictiveEcho(mount: HTMLElement) {
  const predictor = new TerminalPredictiveEcho();
  const prediction = document.createElement("div");
  prediction.className = "goat-ghostty-prediction";
  prediction.setAttribute("aria-hidden", "true");
  prediction.hidden = true;
  prediction.style.cssText = "position:absolute;z-index:1;pointer-events:none;white-space:pre;";
  mount.append(prediction);
  return { predictor, prediction };
}
