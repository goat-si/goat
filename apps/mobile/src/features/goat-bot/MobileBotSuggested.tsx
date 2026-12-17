import type { EnvironmentId } from "@goat2/contracts";
import { Pressable, Text, View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import {
  mobileBotSuggestions,
  type MobileBotSuggestion,
  type MobileBotSuggestionId,
} from "./mobileBotSuggestions";
import { hideMobileBotSuggestion, useMobileBotSuggestedHidden } from "./mobileBotSuggestedHidden";
import { MobileBotCard, MobileBotSectionHeader } from "./mobileBotHomeLayout";
import {
  MobileBotActionChip,
  MobileBotSvgIcon,
  type MobileBotSvgIconName,
} from "./MobileBotSvgChips";
import { useMobileBotComputers } from "./useMobileBotComputers";

const SUGGESTION_ICON: Readonly<Record<MobileBotSuggestionId, MobileBotSvgIconName>> = {
  "pair-computer": "laptop",
  "new-routine": "repeat",
  customize: "sliders",
};

/**
 * Home's Suggested cards: at most two next steps that lead somewhere real, each with Hide, which
 * this device remembers for this bot. Mounted only while Home shows, so it reads nothing before.
 */
export function MobileBotSuggested(props: {
  readonly environmentId: EnvironmentId | null;
  readonly botId: string;
  readonly botName: string;
  readonly member: boolean;
  /** This bot's routines; null while unknown or unreadable. */
  readonly routines: number | null;
  readonly onAct: Partial<Record<MobileBotSuggestionId, () => void>>;
}) {
  const gt = useSafeGT();
  const computers = useMobileBotComputers(props.environmentId);
  const hidden = useMobileBotSuggestedHidden(props.environmentId, props.botId);
  const environmentId = props.environmentId;
  const suggestions = mobileBotSuggestions({
    botName: props.botName,
    member: props.member,
    computers: computers === null ? null : computers.length,
    canPair: props.onAct["pair-computer"] !== undefined,
    routines: props.routines,
    canDraftRoutine: props.onAct["new-routine"] !== undefined,
    canCustomize: props.onAct.customize !== undefined,
    hidden: environmentId === null ? null : hidden,
  }, gt);
  if (environmentId === null || suggestions.length === 0) return null;
  return (
    <View>
      <MobileBotSectionHeader title={gt("Suggested", { $context: "botHome.suggestionsHeading" })} />
      <View className="gap-2">
        {suggestions.map((suggestion) => (
          <SuggestionCard
            key={suggestion.id}
            suggestion={suggestion}
            onAct={props.onAct[suggestion.id]}
            onHide={() => hideMobileBotSuggestion(environmentId, props.botId, suggestion.id)}
          />
        ))}
      </View>
    </View>
  );
}

function SuggestionCard(props: {
  readonly suggestion: MobileBotSuggestion;
  readonly onAct: (() => void) | undefined;
  readonly onHide: () => void;
}) {
  const gt = useSafeGT();
  const { suggestion } = props;
  return (
    // The action row's 44pt targets carry 4pt of air around their 36pt pill, so the bottom inset is 8 + 4 = the top's 12.
    <MobileBotCard flush className="gap-1.5 px-4 pb-2 pt-3">
      <View className="flex-row items-center gap-2">
        <MobileBotSvgIcon
          name={SUGGESTION_ICON[suggestion.id]}
          size={16}
          colorClassName="accent-icon"
          testID={`bot-suggestion-icon-${suggestion.id}`}
        />
        <Text className="flex-1 font-medium text-foreground">{suggestion.title}</Text>
      </View>
      <Text className="text-foreground-muted">{suggestion.body}</Text>
      {/* The step on the leading inset, Hide on the trailing one: both centred on one 44pt line.
          A long step in a long language wraps Hide below it, still on the trailing inset. */}
      <View className="flex-row flex-wrap items-center gap-x-3">
        <MobileBotActionChip
          label={suggestion.action}
          onPress={props.onAct}
          testID={`bot-suggestion-action-${suggestion.id}`}
        />
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Hide suggestion: {title}", { title: suggestion.title })}
          onPress={props.onHide}
          className="ml-auto min-h-[44px] min-w-[44px] items-end justify-center active:opacity-70 android:min-h-[48px] android:min-w-[48px]"
        >
          <Text className="text-sm text-foreground-muted">{gt("Hide")}</Text>
        </Pressable>
      </View>
    </MobileBotCard>
  );
}
