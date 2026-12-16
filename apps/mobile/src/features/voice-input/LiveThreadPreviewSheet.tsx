import { useAtomValue } from "@effect/atom-react";
import { Pressable, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useSafeGT } from "../../i18n/safeGT";
import type { LiveTarget } from "../../state/liveCall";
import { liveThread } from "./liveReply";

/**
 * A glance at a thread without leaving the call: title, where it runs and the latest answer.
 * "Open thread" collapses the call to its pill and navigates; the call keeps running.
 */
export function LiveThreadPreviewSheet(props: {
  readonly target: LiveTarget;
  readonly computer: string | null;
  readonly onOpen: () => void;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const thread = useAtomValue(liveThread(props.target));
  const answer = thread?.projection.messages.findLast(
    (message) => message.role === "assistant" && message.text.trim().length > 0,
  );
  return (
    <View className="absolute inset-0 justify-end">
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Close")}
        onPress={props.onClose}
        className="absolute inset-0 bg-backdrop"
      />
      <View
        accessibilityViewIsModal
        onAccessibilityEscape={props.onClose}
        className="max-h-[50%] gap-3 rounded-t-[20px] bg-sheet-solid px-5 pt-2"
        style={{ paddingBottom: insets.bottom + 16 }}
      >
        <View className="h-1 w-9 self-center rounded-full bg-subtle-strong" />
        <View className="gap-0.5">
          <Text numberOfLines={2} className="text-lg font-goat-medium text-foreground">
            {props.target.title}
          </Text>
          {props.computer ? (
            <Text numberOfLines={1} className="text-xs text-foreground-muted">
              {props.computer}
            </Text>
          ) : null}
        </View>
        <View className="gap-1">
          <Text className="text-xs text-foreground-muted">{gt("Latest answer")}</Text>
          <Text
            numberOfLines={3}
            lineBreakStrategyIOS="hangul-word"
            style={{ textAlign: "left" }}
            className="text-sm leading-5 text-foreground"
          >
            {answer ? answer.text.trim().slice(0, 600) : gt("No answer yet")}
          </Text>
        </View>
        <Pressable
          accessibilityRole="button"
          onPress={props.onOpen}
          className="h-12 items-center justify-center rounded-full bg-primary active:opacity-70"
        >
          <Text className="text-base font-goat-medium text-primary-foreground">
            {gt("Open thread")}
          </Text>
        </Pressable>
      </View>
    </View>
  );
}
