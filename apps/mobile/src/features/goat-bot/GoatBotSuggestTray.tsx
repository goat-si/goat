import { useEffect } from "react";
import { BackHandler, Platform, Pressable, ScrollView, View } from "react-native";

import { AppText } from "../../components/ui/AppText";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import type { GoatBotSuggestion } from "./goatBotComposerTriggers";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";

function accessibilityLabelOf(item: GoatBotSuggestion): string {
  if (item.action !== undefined) return `${item.label}, ${item.description}`;
  if (item.kind === "bot") return `Tag bot ${item.label}`;
  if (item.kind === "thread") return `Mention thread ${item.label}`;
  if (item.kind === "machine") return `Mention machine ${item.label}`;
  return `Insert ${item.label}`;
}

const TRAY_MAX_HEIGHT = 220;

/**
 * The suggestions for a `$`, `@` or `/` typed in the bot chat's box: a short neutral list right
 * above it, one tap to insert. Bounded in height so large font scales and keyboards never clip it,
 * and dismissed by Android hardware Back before leaving the screen.
 */
export function GoatBotSuggestTray(props: {
  readonly items: ReadonlyArray<GoatBotSuggestion>;
  readonly onSelect: (item: GoatBotSuggestion) => void;
  readonly onDismiss?: (() => void) | undefined;
}) {
  const { items, onSelect, onDismiss } = props;
  const body = useScaledTextRole("footnote");
  const caption = useScaledTextRole("label");
  const active = items.length > 0;

  // oxlint-disable-next-line goat/react-effect-budget -- Dismiss the inline suggestion tray on Android hardware Back before popping the screen.
  useEffect(() => {
    if (
      Platform.OS !== "android" ||
      !active ||
      onDismiss === undefined ||
      typeof BackHandler?.addEventListener !== "function"
    ) {
      return;
    }
    const subscription = BackHandler.addEventListener("hardwareBackPress", () => {
      onDismiss();
      return true;
    });
    return () => subscription.remove();
  }, [active, onDismiss]);

  if (!active) return null;
  return (
    <View
      testID="goat-bot-suggest-tray"
      accessibilityRole="menu"
      className="overflow-hidden rounded-2xl border border-border bg-card py-1"
      style={Platform.OS === "android" ? { elevation: 6 } : undefined}
    >
      <ScrollView
        keyboardShouldPersistTaps="always"
        bounces={false}
        style={{ maxHeight: TRAY_MAX_HEIGHT }}
      >
        {items.map((item) => (
          <Pressable
            key={item.id}
            accessibilityRole="menuitem"
            accessibilityLabel={accessibilityLabelOf(item)}
            onPress={() => {
              triggerGoatBotSelectionHaptic();
              onSelect(item);
            }}
            className="min-h-[44px] android:min-h-[48px] flex-row items-center gap-3 px-4 active:opacity-70"
          >
            <AppText numberOfLines={1} className="max-w-[60%] shrink-0 text-foreground" style={body}>
              {item.label}
            </AppText>
            {item.description ? (
              <AppText
                numberOfLines={1}
                className="min-w-0 flex-1 text-foreground-muted"
                style={caption}
              >
                {item.description}
              </AppText>
            ) : null}
          </Pressable>
        ))}
      </ScrollView>
    </View>
  );
}
