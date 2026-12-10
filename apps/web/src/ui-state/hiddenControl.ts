// Props for a board control that GOAT 2 does not expose: it stays in the board's layout but is hidden from people
// and assistive tech (the share chip, the new-bot photo).
import type { El } from "../paper/parts.tsx";

export function hiddenProps(id: string): El {
  return { "data-goat2-hidden-control": id, "aria-hidden": true, tabIndex: -1 };
}
