import { useState } from "react";
import { Pressable, Text, TextInput, View } from "react-native";
import type { BoardPatch } from "../../connection/board-core";
import { uuidv4 } from "../../lib/uuid";
import { useResolveClassNames } from "uniwind";
import { useSafeGT } from "../../i18n/safeGT";
import type { MobileBoardController } from "./useMobileBoard";
import { boardReadOnly, visibleOutcomes } from "./boardPresentation";

export function MobileBoardOverview({
  patch,
  controller,
  canOperate,
}: {
  readonly patch: BoardPatch;
  readonly controller: MobileBoardController;
  readonly canOperate: boolean;
}) {
  const gt = useSafeGT();
  const placeholderStyle = useResolveClassNames("text-foreground-muted");
  const [expanded, setExpanded] = useState(false);
  const [text, setText] = useState("");
  const [conflict, setConflict] = useState(false);
  const [failed, setFailed] = useState(false);
  const readOnly = boardReadOnly(patch.summary);
  async function addOutcome() {
    if (readOnly || !canOperate || !text.trim()) return;
    const result = await controller.updatePlan({
      expectedRevision: patch.summary.planRevision ?? 0,
      goal: patch.summary.goal,
      outcomes: [
        ...patch.outcomes.map(({ id, text }) => ({ id, text })),
        { id: uuidv4(), text: text.trim() },
      ],
    });
    if (result.ok) {
      setText("");
      setConflict(false);
      setFailed(false);
    } else {
      setConflict(result.code === "plan_conflict");
      setFailed(result.code !== "plan_conflict");
    }
  }
  return (
    <View className="m-4 gap-2 rounded-lg border border-border bg-card p-4">
      <Text className="text-xs font-medium text-foreground-muted">{gt("Goal")}</Text>
      <Text className="text-foreground">{patch.summary.goal?.title}</Text>
      <Text className="text-foreground-muted">{patch.summary.goal?.line}</Text>
      <Text className="text-xs font-medium text-foreground-muted">{gt("Outcomes")}</Text>
      {visibleOutcomes(patch.outcomes, expanded).map((item) => (
        <Text key={item.id} className="text-foreground">
          {item.text}
        </Text>
      ))}
      {!expanded && patch.outcomes.length > 3 ? (
        <Pressable
          accessibilityRole="button"
          className="min-h-11 min-w-11 justify-center"
          onPress={() => setExpanded(true)}
        >
          <Text className="text-foreground">{gt("Show all outcomes")}</Text>
        </Pressable>
      ) : null}
      {readOnly ? (
        <Text className="text-foreground-muted">{gt("This board is read-only.")}</Text>
      ) : canOperate ? (
        <View className="flex-row gap-2">
          <TextInput
            value={text}
            onChangeText={setText}
            accessibilityLabel={gt("Add outcome")}
            placeholder={gt("Add outcome")}
            placeholderTextColor={placeholderStyle.color}
            className="min-h-11 flex-1 rounded-lg border border-border px-3 text-foreground"
          />
          <Pressable
            accessibilityRole="button"
            accessibilityState={{ disabled: !text.trim() }}
            disabled={!text.trim()}
            className={
              !text.trim()
                ? "min-h-11 min-w-11 justify-center opacity-50"
                : "min-h-11 min-w-11 justify-center"
            }
            onPress={() => void addOutcome()}
          >
            <Text className="text-foreground">{gt("Add outcome")}</Text>
          </Pressable>
        </View>
      ) : null}
      {conflict ? (
        <Text className="text-foreground">{gt("The plan changed. Review it before saving.")}</Text>
      ) : null}
      {conflict || failed ? (
        <Pressable
          accessibilityRole="button"
          className="min-h-11 min-w-11 justify-center"
          onPress={() => {
            setConflict(false);
            setFailed(false);
            controller.retry();
          }}
        >
          <Text className="text-foreground">{gt("Try again")}</Text>
        </Pressable>
      ) : null}
    </View>
  );
}
