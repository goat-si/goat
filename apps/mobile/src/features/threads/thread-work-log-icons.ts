import type { AppSymbolName } from "../../components/ui/AppSymbol";
import type { ThreadActivityIcon } from "../../lib/threadActivityIcons";

/**
 * The 6 canonical Recessed Precision work-log micro-glyphs (DESIGN.md §1.2.2, INV-09):
 * - `command`: `›_` prompt + underscore
 * - `thought`: ring + center dot (replaces anatomical brain / sparkles)
 * - `fanout`: clean delegation branch (replaces squished horn / hammer / wrench / bolt)
 * - `file`: clean folded document (reads / lists / code files)
 * - `diff`: `±` plus-minus diff glyph (file edits)
 * - `search`: minimal magnifying lens (code & web search)
 */
export type WorkLogMicroGlyphKind = "command" | "thought" | "fanout" | "file" | "diff" | "search";

export const WORK_LOG_MICRO_GLYPH_KINDS: ReadonlyArray<WorkLogMicroGlyphKind> = [
  "command",
  "thought",
  "fanout",
  "file",
  "diff",
  "search",
];

export type WorkRowIconName = AppSymbolName | WorkLogMicroGlyphKind | "browser" | "computer";

const WORK_LOG_MICRO_GLYPH_SET = new Set<string>(WORK_LOG_MICRO_GLYPH_KINDS);

export function isWorkLogMicroGlyph(value: unknown): value is WorkLogMicroGlyphKind {
  return typeof value === "string" && WORK_LOG_MICRO_GLYPH_SET.has(value);
}

export function workRowSymbolName(icon: ThreadActivityIcon): WorkRowIconName {
  switch (icon) {
    case "agent":
      return "thought";
    case "alert":
      return { ios: "exclamationmark.triangle", android: "error" };
    case "browser":
      return { ios: "safari", android: "public" };
    case "check":
      return { ios: "checkmark", android: "check" };
    case "command":
      return "command";
    case "computer":
      return "computer";
    case "code":
      return "file";
    case "edit":
      return "diff";
    case "eye":
    case "folder":
      return "file";
    case "globe":
    case "search":
      return "search";
    case "stop":
      return "stop.fill";
    case "hammer":
    case "wrench":
    case "zap":
      return "fanout";
    case "lock":
      return { ios: "lock", android: "lock" };
    case "message":
      return { ios: "bubble.left", android: "chat_bubble" };
    case "warning":
      return { ios: "xmark", android: "close" };
  }
}
