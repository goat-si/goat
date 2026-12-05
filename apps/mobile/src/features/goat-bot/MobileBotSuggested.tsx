import type { EnvironmentId } from "@goat/contracts";
import { Pressable, Text, View } from "react-native";

import {
  mobileBotSuggestions,
  type MobileBotSuggestion,
  type MobileBotSuggestionId,
} from "./mobileBotSuggestions";
import { hideMobileBotSuggestion, useMobileBotSuggestedHidden } from "./mobileBotSuggestedHidden";
import { useMobileBotComputers } from "./useMobileBotComputers";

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
  });
  if (environmentId === null || suggestions.length === 0) return null;
  return (
    <View className="gap-2">
      <Text className="mt-5 text-xs font-medium text-foreground-muted">Suggested</Text>
      {suggestions.map((suggestion) => (
        <SuggestionCard
          key={suggestion.id}
          suggestion={suggestion}
          onAct={props.onAct[suggestion.id]}
          onHide={() => hideMobileBotSuggestion(environmentId, props.botId, suggestion.id)}
        />
      ))}
    </View>
  );
}

function SuggestionCard(props: {
  readonly suggestion: MobileBotSuggestion;
  readonly onAct: (() => void) | undefined;
  readonly onHide: () => void;
}) {
  const { suggestion } = props;
  return (
    <View className="gap-1 rounded-2xl border border-border bg-grouped-card px-3 py-3">
      <Text className="font-medium text-foreground">{suggestion.title}</Text>
      <Text className="text-foreground-muted">{suggestion.body}</Text>
      <View className="flex-row items-center gap-2 pt-1">
        <Pressable
          accessibilityRole="button"
          onPress={props.onAct}
          className="min-h-[44px] justify-center rounded-full border border-border px-4"
        >
          <Text className="text-foreground">{suggestion.action}</Text>
        </Pressable>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Hide suggestion: ${suggestion.title}`}
          onPress={props.onHide}
          className="min-h-[44px] min-w-[44px] justify-center px-2"
        >
          <Text className="text-foreground-muted">Hide</Text>
        </Pressable>
      </View>
    </View>
  );
}
