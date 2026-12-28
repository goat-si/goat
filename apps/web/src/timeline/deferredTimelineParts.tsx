// Timeline parts a first frame rarely draws, each a chunk of its own (#7115): the body of an expanded tool row, a saved
// HTML visual, a generated media card and a handoff card. They keep the names of what they stand for, so a row only imports them from
// here. markdownPrewarm.ts loads them when the page is idle; app/startContent.ts loads them before the first render when
// the thread it opens already holds one.
import type { ComponentProps } from "react";
import { htmlRenderFrameHeight } from "@goat2/client/runtime/shared/htmlRender";
import { HTML_RENDER_COLUMN_WIDTH } from "@goat2/contracts/agentSurface/html";
import { HTML_RENDER_WIDE_WIDTH } from "@goat2/client/html-render";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import type { MediaGenCard as MediaGenCardType } from "../media-gen/MediaGenCard.tsx";
import { getSharedWidgetViewportLru } from "./widgetViewportLru";
import type { FileChangeInlineDiff as FileChangeInlineDiffType } from "../components/chat/FileChangeInlineDiff";
import type { HandoffCard as HandoffCardType } from "../components/chat/HandoffCard";
import type { HtmlRenderFrame as HtmlRenderFrameType } from "../components/chat/HtmlRenderFrame";
import type { FetchedToolOutput as FetchedToolOutputType, V2ItemInspector as V2ItemInspectorType } from "../components/chat/V2ItemInspector";

export { fileChangeDiffTarget } from "./fileChangeDiffTarget";

const failed = DeferredLoadFailedNotice;
const inspector = () => import("../components/chat/V2ItemInspector");

export const V2ItemInspector = deferredSurface<ComponentProps<typeof V2ItemInspectorType>>(
  () => inspector().then((m) => m.V2ItemInspector),
  { failed },
);
export const FetchedToolOutput = deferredSurface<ComponentProps<typeof FetchedToolOutputType>>(
  () => inspector().then((m) => m.FetchedToolOutput),
  { failed },
);
export const FileChangeInlineDiff = deferredSurface<ComponentProps<typeof FileChangeInlineDiffType>>(
  () => import("../components/chat/FileChangeInlineDiff").then((m) => m.FileChangeInlineDiff),
  { failed },
);

type HtmlRenderFrameProps = ComponentProps<typeof HtmlRenderFrameType>;

/** The frame's own box at the height it will have, so the rows below do not move when it arrives. */
function HtmlRenderFramePending({ htmlRender }: HtmlRenderFrameProps) {
  const height = htmlRenderFrameHeight(
    htmlRender,
    HTML_RENDER_COLUMN_WIDTH,
    getSharedWidgetViewportLru().getCachedHeight(`html-render:${htmlRender.attachmentId}`),
  );
  const wide = htmlRender.mode === "wide";
  return (
    <div data-html-render-pending="" aria-busy="true" className="relative w-full min-w-0" style={wide ? { maxWidth: `${HTML_RENDER_WIDE_WIDTH}px` } : undefined}>
      <div style={{ height }} />
    </div>
  );
}

export const HtmlRenderFrame = deferredSurface<HtmlRenderFrameProps>(
  () => import("../components/chat/HtmlRenderFrame").then((m) => m.HtmlRenderFrame),
  { pending: HtmlRenderFramePending, failed },
);

export const MediaGenCard = deferredSurface<ComponentProps<typeof MediaGenCardType>>(
  () => import("../media-gen/MediaGenCard.tsx").then((m) => m.MediaGenCard),
  { failed },
);

export const HandoffCard = deferredSurface<ComponentProps<typeof HandoffCardType>>(
  () => import("../components/chat/HandoffCard").then((m) => m.HandoffCard),
  { failed },
);

/** The parts a cached thread can show at once, by what its lines hold (app/startContent.ts). */
export const TIMELINE_VISUAL_PARTS = [HtmlRenderFrame, MediaGenCard, HandoffCard];
export const TIMELINE_PARTS = [V2ItemInspector, FetchedToolOutput, FileChangeInlineDiff, ...TIMELINE_VISUAL_PARTS];
