import { useState, type ReactNode } from "react";
import { Pressable, Text, View } from "react-native";

import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";

export const GOAT_BOT_COLLAPSE_MAX_CHARS = 500;
export const GOAT_BOT_COLLAPSE_MAX_LINES = 12;
export const GOAT_BOT_COLLAPSE_MAX_HEIGHT = 240;

/**
 * Long non-streaming bot replies (over ~500 chars or 12 lines, when not already accompanied by
 * `GoatBotDocumentCard`) fold cleanly in-place with a subtle fade and a neutral Show more toggle.
 */
export function shouldCollapseGoatBotBubble(input: {
  readonly text: string;
  readonly streaming?: boolean;
  readonly hasDocumentCard?: boolean;
}): boolean {
  if (input.streaming === true || input.hasDocumentCard === true) return false;
  const trimmed = input.text.trim();
  if (trimmed.length > GOAT_BOT_COLLAPSE_MAX_CHARS) return true;
  return trimmed.split("\n").length > GOAT_BOT_COLLAPSE_MAX_LINES;
}

export function GoatBotCollapsibleBubble(props: {
  readonly text: string;
  readonly streaming?: boolean;
  readonly hasDocumentCard?: boolean;
  /** Matches the surface the fade blends into: inside a bot bubble or over the screen background. */
  readonly fadeSurface?: "bubble" | "screen";
  readonly children: ReactNode;
}) {
  const [expanded, setExpanded] = useState(false);
  const label = useScaledTextRole("label");
  const collapsible = shouldCollapseGoatBotBubble({
    text: props.text,
    streaming: props.streaming,
    hasDocumentCard: props.hasDocumentCard,
  });

  if (!collapsible) return <>{props.children}</>;

  const collapsed = !expanded;
  const fadeClass =
    props.fadeSurface === "screen"
      ? "absolute inset-x-0 bottom-0 h-10 bg-linear-to-b from-screen/0 to-screen"
      : "absolute inset-x-0 bottom-0 h-10 bg-linear-to-b from-goat-bot-message/0 to-goat-bot-message";

  return (
    <View>
      <View
        testID="goat-bot-collapsible-clip"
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
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={expanded ? "Show less" : "Show more"}
        accessibilityState={{ expanded }}
        onPress={() => setExpanded((current) => !current)}
        className="min-h-[44px] self-start justify-center px-1 active:opacity-70"
      >
        <Text className="font-goat-medium text-foreground-muted" style={label}>
          {expanded ? "Show less" : "Show more"}
        </Text>
      </Pressable>
    </View>
  );
}
