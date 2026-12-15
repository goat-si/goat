import { useState } from "react";
import { Pressable, ScrollView, Text, TextInput, View } from "react-native";
import type { BoardMemberRow } from "../../connection/board-core";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useResolveClassNames } from "uniwind";
import { useSafeGT } from "../../i18n/safeGT";
import type { MobileBoardController } from "./useMobileBoard";
import { memberDisplay } from "./boardPresentation";

export function MobileBoardSteer({
  members,
  controller,
  disabled,
  draft,
  setDraft,
  titles,
}: {
  readonly members: ReadonlyArray<BoardMemberRow>;
  readonly controller: MobileBoardController;
  readonly disabled: boolean;
  readonly draft: string;
  readonly setDraft: (value: string) => void;
  readonly titles?: Readonly<Record<string, string>>;
}) {
  const gt = useSafeGT();
  const placeholderStyle = useResolveClassNames("text-foreground-muted");
  const [target, setTarget] = useState<string | null>(null);
  const [held, setHeld] = useState(false);
  const [failed, setFailed] = useState(false);
  const active = members.filter((member) => member.active);
  const selected = active.find((member) => member.memberId === target) ?? active[0];
  const send = async () => {
    if (!selected || held || disabled || !draft.trim()) return;
    const result = await controller.post({
      kind: "instruction",
      text: draft.trim(),
      to: [selected.memberId],
    });
    if (result.ok) {
      setDraft("");
      setFailed(false);
    } else setFailed(true);
  };
  return (
    <View className="mx-4 mb-4 gap-2 rounded-lg border border-border bg-card p-4">
      <Text className="text-xs font-medium text-foreground-muted">{gt("Quick steer")}</Text>
      <ScrollView horizontal contentContainerClassName="flex-row gap-2">
        {active.map((member) => (
          <Pressable
            key={member.memberId}
            className={
              selected?.memberId === member.memberId
                ? "min-h-11 min-w-11 justify-center rounded-full border border-foreground/30 bg-secondary px-3"
                : "min-h-11 min-w-11 justify-center rounded-full border border-border px-3"
            }
            accessibilityRole="button"
            accessibilityState={{ selected: selected?.memberId === member.memberId }}
            onPress={() => setTarget(member.memberId)}
          >
            <Text className="text-foreground">
              {memberDisplay(member.memberId, titles?.[member.threadKey])}
            </Text>
          </Pressable>
        ))}
      </ScrollView>
      <View className="flex-row items-center gap-2">
        <TextInput
          editable={!disabled}
          value={draft}
          onChangeText={setDraft}
          placeholder={gt("What should change?")}
          placeholderTextColor={placeholderStyle.color}
          returnKeyType="send"
          onSubmitEditing={() => void send()}
          accessibilityLabel={gt("Send guidance to {name}", {
            name: selected ? memberDisplay(selected.memberId, titles?.[selected.threadKey]) : "",
          })}
          className="min-h-11 flex-1 rounded-lg border border-border px-3 text-foreground"
        />
        <Pressable
          accessibilityRole="button"
          disabled={disabled || held || !selected || !draft.trim()}
          accessibilityState={{ disabled: disabled || held || !selected || !draft.trim() }}
          className={
            disabled || held || !selected || !draft.trim()
              ? "min-h-11 min-w-11 justify-center opacity-50"
              : "min-h-11 min-w-11 justify-center"
          }
          onPress={() => void send()}
        >
          <Text className="text-foreground">{gt("Send")}</Text>
        </Pressable>
      </View>
      <Pressable
        className="min-h-11 min-w-11 self-start justify-center rounded-lg border border-border px-3"
        accessibilityRole="button"
        onPress={() => setHeld(!held)}
      >
        <Text className="text-foreground">{held ? gt("Resume") : gt("Hold")}</Text>
      </Pressable>
      {held ? (
        <View className="flex-row items-center gap-2">
          <SymbolView
            name="pause"
            size={14}
            tintColorClassName="accent-icon-muted"
          />
          <Text className="text-xs text-foreground-muted">
            {gt("Sending is on hold. Your draft is saved.")}
          </Text>
        </View>
      ) : null}
      {failed ? (
        <Pressable
          accessibilityRole="button"
          className="min-h-11 min-w-11 justify-center"
          onPress={() => void send()}
        >
          <Text className="text-foreground">{gt("Try again")}</Text>
        </Pressable>
      ) : null}
    </View>
  );
}
