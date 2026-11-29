// P3-T TUI hand-off grid (Dev check 205513f96655: the TUI opened with 25 columns). GOAT 2 code, listed in
// docs/PROVENANCE.md. The grid a terminal opened now as a new drawer tab would fit into: the drawer's pane area (where
// v1 ThreadTerminalDrawer draws the active group's panes) measured with a live drawer surface's cell metrics and padding,
// the same numbers that surface's own fit sends as terminal_resize once the new terminal mounts.
import { terminalGridForMount } from "../../../terminal/ghostty/surface";

export type TerminalGrid = { cols: number; rows: number };

/** v1 ThreadTerminalDrawer's terminal list beside the panes once the drawer holds two terminals or more: `w-36` plus
 * the layer's `gap-1.5`, in rem. */
const SIDEBAR_REM = 9 + 0.375;

/**
 * The grid of a new drawer tab in the shown drawer under scope (default: the document), or null when there is none to
 * measure (no shown drawer, no live surface in it yet, or no DOM).
 */
export function measureDrawerTerminalGrid(scope?: ParentNode | null): TerminalGrid | null {
  if (typeof document === "undefined") return null;
  const drawers = (scope ?? document).querySelectorAll<HTMLElement>('[data-thread-terminal-drawer][data-terminal-owner="drawer"]');
  for (const drawer of drawers) {
    if (drawer.getClientRects().length === 0) continue;
    for (const canvas of drawer.querySelectorAll("canvas")) {
      const mount = canvas.parentElement;
      if (!mount || mount.clientWidth <= 0 || mount.clientHeight <= 0) continue;
      // The surface's mount is itself a glass layer; the next one up is the row of the pane area and the terminal list.
      const layer = mount.parentElement?.closest<HTMLElement>("[data-glass-layer]");
      const area = layer?.firstElementChild;
      if (!layer || !(area instanceof HTMLElement)) continue;
      let width = area.clientWidth;
      // A surface is shown, so the drawer holds a terminal: the new tab brings the terminal list if it is not there yet.
      if (layer.childElementCount === 1) {
        width -= SIDEBAR_REM * parseFloat(getComputedStyle(document.documentElement).fontSize);
      }
      const grid = width > 0 && area.clientHeight > 0 ? terminalGridForMount(mount, width, area.clientHeight) : null;
      if (grid) return grid;
    }
  }
  return null;
}
