import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { type EnvironmentId, ThreadId } from "@goat2/contracts";
import { htmlRenderFrameHeight } from "@goat2/shared/htmlRender";
import { lazy, Suspense } from "react";
import { useWindowDimensions, View } from "react-native";

import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { GoatBotBotCaption, goatBotRowGap } from "./GoatBotMessageParts";
import { GOAT_BOT_LIST_PADDING } from "./goatBotListEnd";

// The page is a WebView, loaded only when a chat shows one (as the thread view loads its visuals).
const LazyThreadHtmlRender = lazy(() =>
  import("../threads/HtmlRenderWebView").then((module) => ({ default: module.ThreadHtmlRender })),
);

/** The narrowest frame a page gets, so a split-screen phone still shows it at a readable size. */
const MIN_FRAME_WIDTH = 240;

/**
 * A page the bot made with `html.render`, inline in its chat at the chat's full width, as the thread view draws it
 * (ThreadFeed `html-render` rows) and as the web bot chat keeps it (botChatRows.ts). Open shows it full screen.
 */
export function GoatBotHtmlRenderRow(props: {
  readonly row: Extract<GoatBotRow, { kind: "html-render" }>;
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
}) {
  const { width } = useWindowDimensions();
  const iconColor = useUniwindTheme()["--color-icon-subtle"];
  const { row } = props;
  if (props.environmentId === null || props.threadId === null) return null;
  const frameWidth = Math.max(MIN_FRAME_WIDTH, width - GOAT_BOT_LIST_PADDING * 2);
  return (
    <View className="gap-1.5 self-stretch" style={{ marginTop: goatBotRowGap(row.groupPosition) }}>
      <Suspense fallback={<View style={{ height: htmlRenderFrameHeight(row.render, frameWidth) }} />}>
        <LazyThreadHtmlRender
          slotId={`goat-bot:html-render:${row.id}`}
          environmentId={props.environmentId}
          threadId={ThreadId.make(props.threadId)}
          render={row.render}
          frameWidth={frameWidth}
          iconColor={iconColor}
        />
      </Suspense>
      <GoatBotBotCaption at={row.createdAt} groupPosition={row.groupPosition} />
    </View>
  );
}
