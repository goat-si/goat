// A host board wake (goat2-board wake.rs, an input GOAT wrote with createdBy "system") as one quiet event row, never a
// person's bubble: the wake text is addressed to the agent. The row opens the thread's Board while it is available.
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Haptics from "expo-haptics";
import { View, type ColorValue } from "react-native";
import { SymbolView } from "../../../components/ui/AppSymbol";
import { AppText as Text } from "../../../components/ui/AppText";
import { useSafeGT } from "../../../i18n/safeGT";
import { scopedThreadKey } from "../../../lib/scopedEntities";
import { boardWakeBoardId, useBoardEntry } from "../../../lib/threadBoardEntry";
import { WorkLogIconSlot, WorkLogLabel, WorkLogPressable } from "../work-log-layout";

export function BoardWakeEventRow(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  /** The wake's text; it names the board that woke the thread. */
  readonly text: string;
  readonly timestampLabel: string;
  readonly iconSubtleColor: ColorValue;
}) {
  const gt = useSafeGT();
  const entry = useBoardEntry(scopedThreadKey(props.environmentId, props.threadId));
  // A wake from a board this thread only joined stays a quiet line: the sheet here shows the thread's own board.
  const board = entry !== null && entry.boardId === boardWakeBoardId(props.text) ? entry : null;
  return (
    <View className="mb-3 mt-1">
      <WorkLogPressable
        accessibilityRole={board === null ? "text" : "button"}
        accessibilityLabel={board === null ? gt("Board update") : gt("Open board")}
        disabled={board === null}
        onPress={() => {
          void Haptics.selectionAsync();
          board?.open();
        }}
      >
        <WorkLogIconSlot>
          <SymbolView name="square.grid.2x2" size={14} tintColor={props.iconSubtleColor} type="monochrome" />
        </WorkLogIconSlot>
        <WorkLogLabel>{gt("Board update")}</WorkLogLabel>
        <Text className="shrink-0 font-goat-medium text-xs tabular-nums text-foreground-tertiary">
          {props.timestampLabel}
        </Text>
      </WorkLogPressable>
    </View>
  );
}
