// The info string after a ```live-html fence's language ("wide", "compact", title=...), read one way by the web's
// ChatMarkdown (apps/web v1 seam components/chat/liveVisualShell.ts) and the phone's Markdown splitter
// (apps/mobile features/threads/liveVisualBlocks.ts). The grammar is GOAT 1's (packages/v1/shared/src/htmlRender.ts
// parseLiveHtmlFenceMeta: wide or mode=wide, a quoted or bare title) with the phone's density=compact flag; a title is
// trimmed and a blank one is none, as the phone's header already showed it.

export type LiveVisualFenceMode = "inline" | "wide";

export interface LiveVisualFenceMeta {
  readonly mode: LiveVisualFenceMode;
  readonly compact: boolean;
  readonly title: string | null;
}

const WIDE = /(?:^|\s)(?:mode=)?wide(?=\s|$)/i;
const COMPACT = /(?:^|\s)(?:density=)?compact(?=\s|$)/i;
const TITLE = /(?:^|\s)title=(?:"([^"]*)"|'([^']*)'|(\S+))/i;

export function parseLiveVisualFenceMeta(meta: string | null | undefined): LiveVisualFenceMeta {
  const trimmed = meta?.trim() ?? "";
  if (trimmed.length === 0) return { mode: "inline", compact: false, title: null };
  const titleMatch = TITLE.exec(trimmed);
  const title = (titleMatch?.[1] ?? titleMatch?.[2] ?? titleMatch?.[3])?.trim();
  return {
    mode: WIDE.test(trimmed) ? "wide" : "inline",
    compact: COMPACT.test(trimmed),
    title: title ? title : null,
  };
}
