import { Pressable, Text } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import type { BoardSummaryView } from "../../connection/board-core";

export function MobileBoardPill({
  summary,
  onPress,
}: {
  readonly summary: BoardSummaryView;
  readonly onPress: () => void;
}) {
  const gt = useSafeGT();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={gt("Open board")}
      onPress={onPress}
      className="w-full flex-row items-center gap-2 border-b border-border bg-screen px-4"
      style={{ minHeight: 44 }}
    >
      <Text className="font-semibold text-foreground">{gt("Board")}</Text>
      <Text className="flex-1 text-foreground" numberOfLines={1} ellipsizeMode="tail">
        {summary.goal?.title}
      </Text>
      {summary.attentionCount > 0 ? (
        <Text
          className="text-center text-foreground"
          style={{ minWidth: 28, fontVariant: ["tabular-nums"] }}
        >
          {summary.attentionCount}
        </Text>
      ) : null}
    </Pressable>
  );
}
