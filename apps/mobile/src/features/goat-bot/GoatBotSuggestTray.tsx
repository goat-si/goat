import { resolveFaceColorHex } from "@goat2/bot-face/shapes";
import { goatBotAccent } from "@goat2/client-runtime/goatBot";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useMemo } from "react";
import { BackHandler, Platform, Pressable, ScrollView, View } from "react-native";

import { AppText } from "../../components/ui/AppText";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import type { GoatBotSuggestion, GoatBotTriggerBot } from "./goatBotComposerTriggers";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";

function accessibilityLabelOf(item: GoatBotSuggestion): string {
  if (item.action !== undefined) return `${item.label}, ${item.description}`;
  if (item.kind === "bot") return `Tag bot ${item.label}`;
  if (item.kind === "thread") return `Mention thread ${item.label}`;
  if (item.kind === "machine") return `Mention machine ${item.label}`;
  return `Insert ${item.label}`;
}

function BotSuggestionAvatar(props: {
  readonly bot: GoatBotTriggerBot;
  readonly environmentId?: EnvironmentId | null | undefined;
}) {
  const { bot, environmentId } = props;
  const accent = useMemo(() => {
    const rawColor = bot.color?.trim();
    if (rawColor) {
      return goatBotAccent({ role: "member", color: resolveFaceColorHex(rawColor) });
    }
    return bot.role === "member" ? goatBotAccent({ role: "member", color: undefined }) : null;
  }, [bot.role, bot.color]);
  const emoji =
    bot.role === "member"
      ? (bot.avatar ?? mobileGoatBotMemberPicture({ name: bot.name, avatar: bot.avatar ?? null }))
      : bot.avatar;
  return (
    <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
      <GoatBotFaceAvatar
        state="idle"
        size={20}
        emoji={emoji}
        avatarImageUrl={bot.avatarImageUrl}
        avatarSessionThreadId={bot.avatarSessionThreadId}
        avatarEnvironmentId={environmentId}
        imageCrop={bot.avatarCrop}
        accent={accent}
        surface="chip"
      />
    </View>
  );
}

const TRAY_MAX_HEIGHT = 220;

/**
 * The suggestions for a `$`, `@` or `/` typed in the bot chat's box: a short neutral list right
 * above it, one tap to insert. Bounded in height so large font scales and keyboards never clip it,
 * and dismissed by Android hardware Back before leaving the screen.
 */
export function GoatBotSuggestTray(props: {
  readonly items: ReadonlyArray<GoatBotSuggestion>;
  readonly environmentId?: EnvironmentId | null | undefined;
  readonly onSelect: (item: GoatBotSuggestion) => void;
  readonly onDismiss?: (() => void) | undefined;
}) {
  const { items, environmentId, onSelect, onDismiss } = props;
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
            className="min-h-[44px] android:min-h-[48px] flex-row items-center gap-2.5 px-4 active:opacity-70"
          >
            {item.kind === "bot" && item.bot ? (
              <BotSuggestionAvatar bot={item.bot} environmentId={environmentId} />
            ) : null}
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
