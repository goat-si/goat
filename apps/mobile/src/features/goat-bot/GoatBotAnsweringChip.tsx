import type { ChannelQuestionId, ChannelTaskId } from "@goat2/contracts";
import { useCallback, useState } from "react";
import { Pressable, Text, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import type { GoatBotComposerTarget } from "./goatBotComposerTarget";
import type { MobileTaskChips } from "./mobileBotTaskStatus";

/** The question a typed message answers, from its card's Something else. */
export interface GoatBotAnswerTarget {
  readonly rowId: string;
  readonly taskId: ChannelTaskId;
  /** Absent from servers that do not name a task's questions. */
  readonly questionId?: ChannelQuestionId;
  readonly question: string;
}

/**
 * Which question the message box answers, until sent, stopped, replaced, the conversation changes,
 * or its task records an answer to it. A row that is missing or shows no choices is not closure:
 * it may be unloaded, or a pick still on its way. The server decides a named answer it receives.
 */
export function useGoatBotAnswering(chips: MobileTaskChips, conversation: string) {
  const [held, setHeld] = useState<{
    readonly target: GoatBotAnswerTarget;
    readonly conversation: string;
  } | null>(null);
  const questionId = held?.target.questionId;
  const answered =
    held !== null &&
    questionId !== undefined &&
    chips
      .get(held.target.taskId)
      ?.answeredQuestions?.some((answer) => answer.questionId === questionId) === true;
  if (held !== null && (held.conversation !== conversation || answered)) {
    setHeld(null);
  }
  const target = held !== null && held.conversation === conversation ? held.target : null;
  /** Another question's Something else: its own target, or none for a question no task asked. */
  const start = useCallback(
    (next: GoatBotAnswerTarget | null) =>
      setHeld(next === null ? null : { target: next, conversation }),
    [conversation],
  );
  const stop = useCallback(() => setHeld(null), []);
  return { target, start, stop };
}

/** Above the message box while it answers a question: what it answers, and a way out. */
export function GoatBotAnsweringChip(props: {
  readonly target: GoatBotAnswerTarget;
  /** Files are in the box; an answer cannot carry them. */
  readonly blockedByFiles: boolean;
  readonly onStop: () => void;
}) {
  const gt = useSafeGT();
  const label = useScaledTextRole("label");
  return (
    <View className="gap-1">
      <View className="flex-row items-center gap-1 self-start rounded-full border border-border pl-3">
        <Text
          numberOfLines={1}
          accessibilityLabel={gt("Answering: {question}", { question: props.target.question })}
          className="shrink text-foreground-muted"
          style={label}
        >
          {gt("Answering “{question}”", { question: props.target.question })}
        </Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Stop answering")}
          onPress={props.onStop}
          className="min-h-[44px] min-w-[44px] items-center justify-center"
        >
          <SymbolView name="xmark" size={11} tintColorClassName="accent-icon-muted" />
        </Pressable>
      </View>
      {props.blockedByFiles ? (
        <Text accessibilityRole="alert" className="text-danger-foreground" style={label}>
          {gt("An answer can't carry files. Remove them to send it.")}
        </Text>
      ) : null}
    </View>
  );
}

/**
 * Above the message box while it is addressed to another bot (picked with `@`): who gets the message, and a way back
 * to the chat's own bot. A typed `@handle` no bot answers to says so here instead of sending.
 */
export function GoatBotTargetChip(props: {
  readonly target: GoatBotComposerTarget | null;
  readonly onClear: () => void;
  /** A typed `@handle` that no active bot answers to; nothing was sent. */
  readonly unknownHandle: string | null;
}) {
  const gt = useSafeGT();
  const label = useScaledTextRole("label");
  if (props.target === null && props.unknownHandle === null) return null;
  return (
    <View className="gap-1">
      {props.target !== null ? (
        <View className="flex-row items-center gap-1 self-start rounded-full border border-border pl-3">
          <Text
            numberOfLines={1}
            accessibilityLabel={gt("Sending to {name}", { name: props.target.name })}
            className="shrink text-foreground"
            style={label}
          >
            {gt("To {name}", { name: props.target.name })}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Stop sending to {name}", { name: props.target.name })}
            onPress={props.onClear}
            className="min-h-[44px] min-w-[44px] items-center justify-center"
          >
            <SymbolView name="xmark" size={11} tintColorClassName="accent-icon-muted" />
          </Pressable>
        </View>
      ) : null}
      {props.unknownHandle !== null ? (
        <Text accessibilityRole="alert" className="text-danger-foreground" style={label}>
          {gt("No active bot is named {handle}. Pick one from the @ list.", { handle: props.unknownHandle })}
        </Text>
      ) : null}
    </View>
  );
}
