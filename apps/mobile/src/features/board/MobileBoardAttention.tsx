import { Pressable, Text, View } from "react-native";
import type { BoardPatch } from "../../connection/board-core";
import { useSafeGT } from "../../i18n/safeGT";
import { seqLabel } from "./boardPresentation";

export function MobileBoardAttention({
  patch,
  onJump,
}: {
  readonly patch: BoardPatch;
  readonly onJump: (seq: number) => void;
}) {
  const gt = useSafeGT();
  return (
    <View className="mx-4 mb-4 gap-2 rounded-lg border border-border bg-card p-4">
      <Text className="text-xs font-medium text-foreground-muted">{gt("Needs you")}</Text>
      {patch.attention.length === 0 ? (
        <Text className="text-foreground-muted">{gt("Nothing needs your attention.")}</Text>
      ) : (
        patch.attention.map((item) => {
          const entry = item.entries[item.entries.length - 1];
          const event = patch.events.find((candidate) => candidate.eventId === entry?.eventId);
          const seq = entry?.seq ?? item.latestSeq;
          return (
            <View key={item.rootEventId} className="flex-row gap-2">
              <Text className="flex-1 text-foreground">
                {event?.text ?? gt("This update is unavailable.")}
              </Text>
              <Pressable
                className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border px-2"
                accessibilityRole="button"
                accessibilityLabel={gt("Go to #{seq}", { seq })}
                onPress={() => onJump(seq)}
              >
                <Text style={{ fontVariant: ["tabular-nums"] }} className="text-xs text-foreground">
                  {seqLabel(seq)}
                </Text>
              </Pressable>
            </View>
          );
        })
      )}
    </View>
  );
}
