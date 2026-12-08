import { ThreadMediaVisibleContext } from "../ThreadMarkdownVideo";
import { useViewabilityAmount } from "@legendapp/list/react-native";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type { ThreadFeedEntry } from "../../../lib/threadActivity";
import type { ThreadFeedRow } from "../pending-thread-feed";
import {
  quantizeMobileWidgetVisibilityBucket,
  ThreadWidgetVisibilityContext,
  type MobileWidgetVisibility,
} from "../widgetWebViewLru";

const INITIAL_WIDGET_VISIBILITY: MobileWidgetVisibility = { visible: false, sizeVisible: 0 };
const PLAIN_VISIBLE_VISIBILITY: MobileWidgetVisibility = { visible: true, sizeVisible: 1 };

export function rowTracksWidgetSizeVisible(entry: ThreadFeedRow): boolean {
  if (entry.type === "html-render" || entry.type === "mcp-app") return true;
  if (entry.type === "message" && entry.message.role === "assistant") {
    // Streaming live-html widgets already win LRU priority via `streaming: true`, so plain
    // streaming prose avoids per-line `sizeVisible` re-renders; once complete, `quietThreadAtom`
    // delivers the final text and enables `sizeVisible` if the message contains `live-html`.
    return /live-html/i.test(entry.message.text);
  }
  return false;
}

export function ThreadMediaVisibility(props: {
  readonly trackSizeVisible: boolean;
  readonly children: ReactNode;
}) {
  const { trackSizeVisible } = props;
  const [visibility, setVisibility] = useState<MobileWidgetVisibility>(INITIAL_WIDGET_VISIBILITY);
  const lastSizeVisibleRef = useRef(0);
  useEffect(() => {
    if (!trackSizeVisible) return;
    const sizeVisible = lastSizeVisibleRef.current;
    const nextVisible = sizeVisible > 0;
    setVisibility((prev) =>
      prev.visible === nextVisible && prev.sizeVisible === sizeVisible
        ? prev
        : { visible: nextVisible, sizeVisible },
    );
  }, [trackSizeVisible]);
  useViewabilityAmount<ThreadFeedEntry>(
    useCallback(
      (token) => {
        const bucket = quantizeMobileWidgetVisibilityBucket(token.sizeVisible, token.size);
        lastSizeVisibleRef.current = bucket;
        const nextVisible = bucket > 0;
        if (!trackSizeVisible) {
          setVisibility((prev) =>
            prev.visible === nextVisible
              ? prev
              : nextVisible
                ? PLAIN_VISIBLE_VISIBILITY
                : INITIAL_WIDGET_VISIBILITY,
          );
          return;
        }
        setVisibility((prev) =>
          prev.visible === nextVisible && prev.sizeVisible === bucket
            ? prev
            : { visible: nextVisible, sizeVisible: bucket },
        );
      },
      [trackSizeVisible],
    ),
  );
  return (
    <ThreadMediaVisibleContext value={visibility.visible}>
      <ThreadWidgetVisibilityContext value={visibility}>
        {props.children}
      </ThreadWidgetVisibilityContext>
    </ThreadMediaVisibleContext>
  );
}
