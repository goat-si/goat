import { Pressable, Text, View } from "react-native";

import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import type { GoatBotSuggestion } from "./goatBotComposerTriggers";

function accessibilityLabelOf(item: GoatBotSuggestion): string {
  if (item.action !== undefined) return `${item.label}, ${item.description}`;
  if (item.kind === "thread") return `Mention thread ${item.label}`;
  if (item.kind === "machine") return `Mention machine ${item.label}`;
  return `Insert ${item.label}`;
}

/**
 * The suggestions for a `$`, `@` or `/` typed in the bot chat's box: a short neutral list right
 * above it, one tap to insert. It exists only while a trigger has matches; the idle box keeps its
 * single messenger row.
 */
export function GoatBotSuggestTray(props: {
  readonly items: ReadonlyArray<GoatBotSuggestion>;
  readonly onSelect: (item: GoatBotSuggestion) => void;
}) {
  const body = useScaledTextRole("footnote");
  const caption = useScaledTextRole("label");
  if (props.items.length === 0) return null;
  return (
    <View
      testID="goat-bot-suggest-tray"
      accessibilityRole="menu"
      className="overflow-hidden rounded-2xl border border-border bg-card py-1"
    >
      {props.items.map((item) => (
        <Pressable
          key={item.id}
          accessibilityRole="menuitem"
          accessibilityLabel={accessibilityLabelOf(item)}
          onPress={() => props.onSelect(item)}
          className="min-h-[44px] flex-row items-center gap-3 px-4 active:opacity-70"
        >
          <Text numberOfLines={1} className="max-w-[60%] shrink-0 text-foreground" style={body}>
            {item.label}
          </Text>
          {item.description ? (
            <Text
              numberOfLines={1}
              className="min-w-0 flex-1 text-foreground-muted"
              style={caption}
            >
              {item.description}
            </Text>
          ) : null}
        </Pressable>
      ))}
    </View>
  );
}
