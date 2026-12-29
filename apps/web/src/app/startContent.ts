// Load HTML and visual chunks with the route only when cached content needs them for the first frame.
// Otherwise prewarm at idle.
import type { HostClient } from "../host/client.ts";
import type { LogLine } from "../host/wire.ts";
import type { UiState } from "../ui-state/uiState.ts";

/** A tag, comment or declaration as an HTML parser reads one. Code spans match too: that only loads the parser early. */
const RAW_HTML = /<(?:[A-Za-z][^<>\n]*>|\/[A-Za-z]|!)/;
const VISUAL = /human_handoff|html_render|html\.render|image_gen|imageGen|"media[._]/;

export interface StartContent {
  readonly html: boolean;
  readonly visuals: boolean;
}

/** Reads the cached lines the start screen draws: the open thread's, or in Bots any cached thread's (its chat's id is
 * known only once the bots are). */
export function startContentOf(threads: Readonly<Record<string, { readonly lines: ReadonlyArray<LogLine> }>>, state: Pick<UiState, "mode" | "threadId">): StartContent {
  const views = state.mode === "threads" ? [state.threadId ? threads[state.threadId] : undefined] : state.mode === "bots" ? Object.values(threads) : [];
  let html = false;
  let visuals = false;
  for (const view of views) {
    for (const line of view?.lines ?? []) {
      if (line.type !== "item.completed") continue;
      const item = line.item as { readonly type?: unknown; readonly text?: unknown; readonly markdown?: unknown };
      const text = typeof item.text === "string" ? item.text : typeof item.markdown === "string" ? item.markdown : null;
      if (text !== null) html ||= RAW_HTML.test(text);
      else visuals ||= VISUAL.test(JSON.stringify(item));
    }
  }
  return { html, visuals };
}

export function preloadStartContent(client: Pick<HostClient, "getSnapshot">, state: Pick<UiState, "mode" | "threadId">): Promise<unknown> | null {
  const { html, visuals } = startContentOf(client.getSnapshot().state.threads, state);
  const loads = [
    ...(html ? [import("../lib/markdown/markdownHtmlParser.ts").then((m) => m.loadMarkdownHtmlParser())] : []),
    ...(visuals ? [import("../timeline/deferredTimelineParts.tsx").then((m) => Promise.all(m.TIMELINE_VISUAL_PARTS.map((part) => part.preload())))] : []),
  ];
  return loads.length === 0 ? null : Promise.all(loads);
}
