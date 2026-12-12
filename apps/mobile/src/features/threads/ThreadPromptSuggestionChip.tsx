import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  dismissGoat2PromptSuggestion,
  getGoat2PromptSuggestion,
  subscribeGoat2PromptSuggestions,
} from "@goat2/client-runtime/goat2/prompt-suggestions";
import { useSyncExternalStore } from "react";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";

const CHIP_HEIGHT = 32;

/**
 * The host's next-prompt suggestion as one neutral row above the composer, only for an empty composer of a thread whose
 * last run finished with nobody waiting and plan mode off. Tapping it fills the composer (it is never sent for the
 * person); x dismisses it for the run it follows, and so does typing (the composer calls
 * `dismissGoat2PromptSuggestion` when its text changes).
 */
export function ThreadPromptSuggestionChip(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly idle: boolean;
  readonly needsYou: boolean;
  readonly planMode: boolean;
  readonly draftEmpty: boolean;
  readonly onFill: (text: string) => void;
}) {
  const gt = useSafeGT();
  const environmentId = String(props.environmentId);
  const threadId = String(props.threadId);
  const suggestion = useSyncExternalStore(subscribeGoat2PromptSuggestions, () =>
    getGoat2PromptSuggestion(environmentId, threadId),
  );
  if (suggestion === null || !props.idle || props.needsYou || props.planMode || !props.draftEmpty) {
    return null;
  }
  return (
    <View
      testID="thread-prompt-suggestion"
      className="mb-1.5 flex-row items-center self-start rounded-full border border-border bg-grouped-card"
      style={{ height: CHIP_HEIGHT, maxWidth: "100%" }}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Use suggestion: {text}", { text: suggestion.text })}
        className="min-w-0 shrink justify-center pl-3 pr-1"
        style={{ height: CHIP_HEIGHT }}
        onPress={() => {
          dismissGoat2PromptSuggestion(environmentId, threadId);
          props.onFill(suggestion.text);
        }}
      >
        <Text numberOfLines={1} className="text-sm text-foreground-muted">
          {suggestion.text}
        </Text>
      </Pressable>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Dismiss suggestion")}
        hitSlop={8}
        className="items-center justify-center pl-1 pr-2.5"
        style={{ height: CHIP_HEIGHT }}
        onPress={() => dismissGoat2PromptSuggestion(environmentId, threadId)}
      >
        <SymbolView name="xmark" size={11} tintColorClassName="accent-foreground-muted" />
      </Pressable>
    </View>
  );
}
