// UX audit R13 (coordinator decision 2026-12-07): bot home keeps its chat column at least 480 px wide. Below a 1024 px
// window, or wherever docking the inspector beside the chat would leave the chat narrower than that (the shared sidebar
// open at its own width), the inspector opens as an overlay sheet instead of a third inline pane.
import { RAIL_WIDTH } from "../shell/TopBar.tsx";

export const BOT_PANEL_SHEET_BELOW = 1024;
export const BOT_CHAT_MIN_WIDTH = 480;
/** The inspector's docked width (paper/parts.tsx Panel). */
export const BOT_PANEL_WIDTH = 320;
/** Left gutter kept open beside the right panel when it opens as an overlay sheet (`calc(100% - 16px)`). */
export const BOT_PANEL_SHEET_GUTTER = 16;
/** The main well's gutters: its 8 px right margin and the 2 px sidebar seam. */
const SHELL_GUTTERS = 10;

/** The media query under which the bot's right panel is a sheet, given the inline sidebar's width (0 when closed). */
export function botPanelSheetQuery(sidebarInlineWidth: number): string {
  const docked = RAIL_WIDTH + Math.max(0, Math.round(sidebarInlineWidth)) + SHELL_GUTTERS + BOT_PANEL_WIDTH + BOT_CHAT_MIN_WIDTH;
  return `(max-width: ${Math.max(BOT_PANEL_SHEET_BELOW, docked) - 1}px)`;
}

export const BOT_PANEL_SHEET_SELECTOR = '[data-right-panel-overlay="true"]';
