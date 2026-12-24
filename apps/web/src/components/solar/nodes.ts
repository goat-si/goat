/**
 * Solar Linear glyph data for code that draws icons itself (context menus, injected markup).
 * React call sites import components from `~/components/solar` instead.
 */
import type { IconNode } from "./iconNode";
import * as solar from "./solar.generated";

export const Box = solar.box;

/** Crisp 1.5px stroke `›_` terminal prompt glyph (matching TimelineToolActivityIcon). */
export const TERMINAL_PROMPT_NODE: IconNode = [
  [
    "path",
    {
      d: "M4.5 7.5L10 12L4.5 16.5",
      "stroke-width": "1.5",
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
    },
  ],
  [
    "path",
    {
      d: "M12.5 17H19.5",
      "stroke-width": "1.5",
      "stroke-linecap": "round",
    },
  ],
];

/** Clean 1.75px stroke geometric bot/agent head glyph (replaces solar.ghost). */
export const BOT_GEOMETRIC_NODE: IconNode = [
  ["rect", { x: "4", y: "7", width: "16", height: "12", rx: "3", "stroke-width": "1.75" }],
  ["path", { d: "M12 3.5V7", "stroke-width": "1.75", "stroke-linecap": "round" }],
  ["circle", { cx: "9.5", cy: "13", r: "1.1", fill: "currentColor", stroke: "none" }],
  ["circle", { cx: "14.5", cy: "13", r: "1.1", fill: "currentColor", stroke: "none" }],
];

/** Clean 1.75px stroke geometric concentric thought/memory ring + center dot (replaces solar.brain). */
export const BRAIN_GEOMETRIC_NODE: IconNode = [
  ["circle", { cx: "12", cy: "12", r: "8", "stroke-width": "1.75" }],
  ["circle", { cx: "12", cy: "12", r: "2.25", fill: "currentColor", stroke: "none" }],
];

/** Clean 1.75px stroke geometric facet/diamond node (replaces solar.stars). */
export const SPARKLES_GEOMETRIC_NODE: IconNode = [
  ["path", { d: "M12 3.5L20.5 12L12 20.5L3.5 12Z", "stroke-width": "1.75", "stroke-linejoin": "round" }],
  ["circle", { cx: "12", cy: "12", r: "1.75", fill: "currentColor", stroke: "none" }],
];

/**
 * Unified Recessed Precision split/panel icon family (24x24 viewBox, 18x16 rx=3 outer frame,
 * uniform 1.75px stroke width and matching divider weight across all panel & split controls).
 */
const PANEL_FRAME_RECT = [
  "rect",
  { x: "3", y: "4", width: "18", height: "16", rx: "3", "stroke-width": "1.75" },
] as const;

export const PANEL_LEFT_NODE: IconNode = [
  PANEL_FRAME_RECT,
  ["path", { d: "M9 4.5V19.5", "stroke-width": "1.75" }],
];

export const PANEL_LEFT_CLOSE_NODE: IconNode = [
  PANEL_FRAME_RECT,
  ["path", { d: "M9 4.5V19.5", "stroke-width": "1.75" }],
  [
    "path",
    {
      d: "M16 9.5L13.5 12L16 14.5",
      "stroke-width": "1.75",
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
    },
  ],
];

export const PANEL_RIGHT_NODE: IconNode = [
  PANEL_FRAME_RECT,
  ["path", { d: "M15 4.5V19.5", "stroke-width": "1.75" }],
];

export const PANEL_BOTTOM_NODE: IconNode = [
  PANEL_FRAME_RECT,
  ["path", { d: "M3.5 14.5H20.5", "stroke-width": "1.75" }],
];

export const COLUMNS_2_NODE: IconNode = [
  PANEL_FRAME_RECT,
  ["path", { d: "M12 4.5V19.5", "stroke-width": "1.75" }],
];

export const ROWS_2_NODE: IconNode = [
  PANEL_FRAME_RECT,
  ["path", { d: "M3.5 12H20.5", "stroke-width": "1.75" }],
];

export const ROWS_3_NODE: IconNode = [
  PANEL_FRAME_RECT,
  ["path", { d: "M3.5 9.33H20.5", "stroke-width": "1.75" }],
  ["path", { d: "M3.5 14.67H20.5", "stroke-width": "1.75" }],
];

/** Context menu glyphs keyed by the icon names that `ContextMenuItem.icon` carries. */
export const CONTEXT_MENU_ICONS: Readonly<Record<string, IconNode>> = {
  archive: solar.archive,
  check: solar.check,
  "arrow-up-from-line": solar.arrowUpFromLine,
  timer: solar.stopwatch,
  "chevron-right": solar.altArrowRight,
  "circle-check": solar.checkCircle,
  clock: solar.clockCircle,
  pencil: solar.pen,
  copy: solar.copy,
  folder: solar.folder,
  "git-branch": solar.gitBranch,
  "git-fork": solar.gitFork,
  hash: solar.hashtag,
  "mail-open": solar.letterOpened,
  "message-square-plus": solar.chatRoundAdd,
  link: solar.link,
  unlink: solar.unlink,
  "more-horizontal": solar.menuDots,
  pin: solar.pin,
  "pin-off": solar.pin,
  "refresh-cw": solar.refresh,
  "rotate-ccw": solar.restart,
  settings: solar.settings,
  "folder-plus": solar.addFolder,
  "folder-tree": solar.folderTree,
  "text-search": solar.fileSearch,
  trash: solar.trashBinMinimalistic,
  "external-link": solar.squareArrowRightUp,
};

/** Static SVG markup for surfaces that inject HTML, such as inline composer chips. */
export function iconSvgMarkup(node: IconNode): string {
  const children = node
    .map(([tag, attrs]) => {
      const attributes = Object.entries(attrs)
        .map(([name, value]) => " " + name + '="' + value + '"')
        .join("");
      return "<" + tag + attributes + "/>";
    })
    .join("");
  return (
    '<svg width="100%" height="100%" viewBox="0 0 24 24" fill="none" stroke="currentColor">' +
    children +
    "</svg>"
  );
}
