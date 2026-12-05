import {
  durableDecisionAnswer,
  typedDecisionAnswer,
  type DecisionItem,
} from "@goat/client-runtime/state/decision-inbox";
import type { DecisionAnswerInput } from "@goat/contracts";
import { useState } from "react";
import { View } from "react-native";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";

/**
 * A decision an agent asked for: pick one option; the choice goes back to it. When the host takes typed answers
 * (`freeText`, host_status decisionFreeText) the person may write their own answer instead, GOAT 1's "Or write your
 * own answer" (apps/web/src/components/decisions/DecisionUserInputForm.tsx:108-129 @916b5ccc1b2); typed words win
 * over the selected option, as there.
 */
export function DecisionDurableCard(props: {
  readonly item: Extract<DecisionItem, { kind: "decision" }>;
  readonly draft: { readonly optionId: string | null } | undefined;
  readonly disabled: boolean;
  readonly responding: boolean;
  readonly freeText?: boolean;
  readonly onChange: (optionId: string) => void;
  readonly onSubmit: (answer: DecisionAnswerInput) => void;
}) {
  const { decision } = props.item;
  // Typed words belong to the decision they were written for: when the card moves on to another decision they are
  // gone, never sent as that decision's answer.
  const [draftText, setDraftText] = useState<{ readonly id: string; readonly text: string }>({
    id: decision.id,
    text: "",
  });
  const typed = draftText.id === decision.id ? draftText.text : "";
  const setTyped = (text: string) => setDraftText({ id: decision.id, text });
  const typing = props.freeText === true && typed.trim().length > 0;
  const optionId = typing ? null : (props.draft?.optionId ?? decision.recommended);
  const chosen = decision.options.find((option) => option.id === optionId);
  const answer = typing
    ? typedDecisionAnswer(decision, typed)
    : optionId === null
      ? null
      : durableDecisionAnswer(decision, optionId);
  return (
    <View className="gap-3 rounded-[20px] border border-border bg-card-alt p-4">
      <Text className="font-goat-bold text-lg text-foreground">{decision.title}</Text>
      {decision.context ? (
        <Text className="text-sm text-foreground-muted">{decision.context}</Text>
      ) : null}
      {decision.options.map((option) => (
        <Button
          key={option.id}
          label={option.label + (decision.recommended === option.id ? " (recommended)" : "")}
          tone={optionId === option.id ? "primary" : "secondary"}
          selected={optionId === option.id}
          fullWidth
          disabled={props.disabled}
          onPress={() => {
            setTyped("");
            props.onChange(option.id);
          }}
        />
      ))}
      {chosen?.consequence ? (
        <Text className="text-xs text-foreground-muted">{chosen.consequence}</Text>
      ) : null}
      {props.freeText === true ? (
        <TextInput
          accessibilityLabel="Or write your own answer"
          placeholder="Or write your own answer"
          value={typed}
          editable={!props.disabled && !props.responding}
          multiline
          maxLength={4000}
          onChangeText={setTyped}
          className="min-h-[54px] rounded-2xl border border-input-border bg-input px-3.5 py-3 font-sans text-base text-foreground"
        />
      ) : null}
      <Button
        label={props.responding ? "Waiting for the decision to update…" : "Submit decision"}
        fullWidth
        tone="primary"
        disabled={props.disabled || props.responding || answer === null}
        onPress={() => {
          if (answer !== null) props.onSubmit(answer);
        }}
      />
    </View>
  );
}
