import { useState, type ReactNode } from "react";
import { Pressable, Text, View } from "react-native";

import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { hasGoatBotInlineMedia, hasGoatBotLiveVisual } from "./goatBotLiveVisuals";

export const GOAT_BOT_COLLAPSE_MAX_CHARS = 500;
export const GOAT_BOT_COLLAPSE_MAX_LINES = 12;
export const GOAT_BOT_COLLAPSE_MAX_HEIGHT = 240;

/**
 * Long non-streaming bot replies (over ~500 chars or 12 lines, headings or not) fold cleanly
 * in-place with a subtle fade and a neutral Show more toggle.
 * A reply holding a live visual never folds: the fold would clip the chart or page.
 */
export function shouldCollapseGoatBotBubble(input: {
  readonly text: string;
  readonly streaming?: boolean;
}): boolean {
  if (input.streaming === true) return false;
  const trimmed = input.text.trim();
  const long =
    trimmed.length > GOAT_BOT_COLLAPSE_MAX_CHARS ||
    trimmed.split("\n").length > GOAT_BOT_COLLAPSE_MAX_LINES;
  return long && !hasGoatBotLiveVisual(trimmed) && !hasGoatBotInlineMedia(trimmed);
}

export function GoatBotCollapsibleBubble(props: {
  readonly text: string;
  readonly streaming?: boolean;
  /** Matches the surface the fade blends into: inside a bot bubble or over the screen background. */
  readonly fadeSurface?: "bubble" | "screen";
  readonly children: ReactNode;
}) {
  const [expanded, setExpanded] = useState(false);
  const label = useScaledTextRole("label");
  const collapsible = shouldCollapseGoatBotBubble({
    text: props.text,
    streaming: props.streaming,
  });

  const collapsed = collapsible && !expanded;
  const fadeClass =
    props.fadeSurface === "screen"
      ? "absolute inset-x-0 bottom-0 h-10 bg-linear-to-b from-screen/0 to-screen"
      : "absolute inset-x-0 bottom-0 h-10 bg-linear-to-b from-goat-bot-message/0 to-goat-bot-message";

  return (
    // One tree whether or not the reply folds (owner 2026-12-06): a long reply that stops streaming only gains the clip
    // style, the fade and the toggle, so its markdown (and any live visual in it) is never remounted.
    <View>
      <View
        testID={collapsible ? "goat-bot-collapsible-clip" : undefined}
        style={collapsed ? { maxHeight: GOAT_BOT_COLLAPSE_MAX_HEIGHT, overflow: "hidden" } : undefined}
      >
        {props.children}
        {collapsed ? (
          <View
            testID="goat-bot-collapsible-fade"
            pointerEvents="none"
            className={fadeClass}
          />
        ) : null}
      </View>
      {collapsible ? <Pressable
        accessibilityRole="button"
        accessibilityLabel={expanded ? "Show less" : "Show more"}
        accessibilityState={{ expanded }}
        onPress={() => setExpanded((current) => !current)}
        className="min-h-[44px] self-start justify-center px-1 active:opacity-70"
      >
        <Text className="font-goat-medium text-foreground-muted" style={label}>
          {expanded ? "Show less" : "Show more"}
        </Text>
      </Pressable> : null}
    </View>
  );
}
