import { goatBotAccent } from "@goat2/client-runtime/goatBot";
import { memo, useMemo } from "react";
import { Pressable, ScrollView, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import { formatGoatBotAtHandle, type GoatBotTagTarget } from "./goatBotAtTag";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";

function BotTagAvatar(props: { readonly bot: GoatBotTagTarget }) {
  const { bot } = props;
  const accent = useMemo(
    () =>
      bot.role === "member"
        ? goatBotAccent({ role: "member", color: bot.color?.toUpperCase() })
        : null,
    [bot.role, bot.color],
  );
  const emoji =
    bot.role === "member" ? (bot.avatar ?? mobileGoatBotMemberPicture(bot)) : bot.avatar;
  return (
    <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
      <GoatBotFaceAvatar state="idle" size={20} emoji={emoji} accent={accent} surface="chip" />
    </View>
  );
}

/**
 * Neutral monochrome top `@` bot tagger pinned cleanly above the bot conversation.
 * One tap tags/untags `@<bot>` for the outgoing message; long-pressing (or tapping Open on
 * an active tag for another bot) switches directly into that bot's conversation.
 */
export const MobileBotTagBar = memo(function MobileBotTagBar(props: {
  readonly bots: ReadonlyArray<GoatBotTagTarget>;
  readonly currentBotId: string | null;
  readonly taggedBotId: string | null;
  readonly onToggleTag: (botId: string) => void;
  readonly onClearTag: () => void;
  readonly onSwitchBot?: ((bot: GoatBotTagTarget) => void) | undefined;
}) {
  const gt = useSafeGT();
  const labelStyle = useScaledTextRole("label");
  const { bots, currentBotId, taggedBotId, onToggleTag, onClearTag, onSwitchBot } = props;
  if (bots.length < 2) return null;

  const taggedBot = taggedBotId !== null ? (bots.find((b) => b.botId === taggedBotId) ?? null) : null;
  const taggedHandle = taggedBot ? formatGoatBotAtHandle(taggedBot.name, taggedBot.botId) : null;
  const canOpenTagged =
    taggedBot !== null && onSwitchBot !== undefined && taggedBot.botId !== currentBotId;

  return (
    <View
      testID="goat-bot-tag-bar"
      accessibilityRole="toolbar"
      accessibilityLabel={gt("Tag a bot")}
      className="border-b border-border bg-screen"
    >
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        keyboardShouldPersistTaps="always"
        contentContainerStyle={{
          paddingHorizontal: 12,
          paddingVertical: 4,
          gap: 6,
          alignItems: "center",
        }}
      >
        {taggedBot && taggedHandle ? (
          <View
            testID={`goat-bot-tagged-pill-${taggedBot.botId}`}
            className="flex-row items-center rounded-full border border-border bg-secondary"
          >
            <Pressable
              testID="goat-bot-tagged-active"
              accessibilityRole="button"
              accessibilityState={{ selected: true }}
              accessibilityLabel={gt("Tagged @{name}", { name: taggedHandle })}
              onPress={() => {
                triggerGoatBotSelectionHaptic();
                onClearTag();
              }}
              className="min-h-[44px] android:min-h-[48px] flex-row items-center gap-1.5 pl-2 pr-1.5 active:opacity-75"
            >
              <BotTagAvatar bot={taggedBot} />
              <AppText
                numberOfLines={1}
                className="max-w-[140px] font-semibold text-foreground"
                style={labelStyle}
              >
                {`@${taggedHandle}`}
              </AppText>
            </Pressable>
            {canOpenTagged ? (
              <Pressable
                testID={`goat-bot-tag-open-${taggedBot.botId}`}
                accessibilityRole="button"
                accessibilityLabel={gt("Open {name} chat", { name: taggedBot.name })}
                onPress={() => {
                  triggerGoatBotSelectionHaptic();
                  onSwitchBot(taggedBot);
                }}
                className="min-h-[44px] min-w-[44px] android:min-h-[48px] android:min-w-[48px] items-center justify-center px-2 active:opacity-75"
              >
                <AppText className="text-foreground-muted" style={labelStyle}>
                  {gt("Open")}
                </AppText>
              </Pressable>
            ) : null}
            <Pressable
              testID="goat-bot-tag-clear"
              accessibilityRole="button"
              accessibilityLabel={gt("Remove @{name} tag", { name: taggedHandle })}
              onPress={() => {
                triggerGoatBotSelectionHaptic();
                onClearTag();
              }}
              className="min-h-[44px] min-w-[44px] android:min-h-[48px] android:min-w-[48px] items-center justify-center pr-1 active:opacity-75"
            >
              <SymbolView name="xmark" size={11} tintColorClassName="accent-icon-muted" />
            </Pressable>
          </View>
        ) : null}
        {bots.map((bot) => {
          if (bot.botId === taggedBotId) return null;
          const handle = formatGoatBotAtHandle(bot.name, bot.botId);
          const isOther = bot.botId !== currentBotId;
          return (
            <Pressable
              key={bot.botId}
              testID={`goat-bot-tag-chip-${bot.botId}`}
              accessibilityRole="button"
              accessibilityState={{ selected: false }}
              accessibilityLabel={gt("Tag @{name}", { name: handle })}
              onPress={() => {
                triggerGoatBotSelectionHaptic();
                onToggleTag(bot.botId);
              }}
              onLongPress={
                isOther && onSwitchBot
                  ? () => {
                      triggerGoatBotSelectionHaptic();
                      onSwitchBot(bot);
                    }
                  : undefined
              }
              className="min-h-[44px] android:min-h-[48px] flex-row items-center gap-1.5 rounded-full border border-border bg-card pl-2 pr-3 active:opacity-75"
            >
              <BotTagAvatar bot={bot} />
              <AppText
                numberOfLines={1}
                className="max-w-[140px] text-foreground"
                style={labelStyle}
              >
                {`@${handle}`}
              </AppText>
            </Pressable>
          );
        })}
      </ScrollView>
    </View>
  );
});
