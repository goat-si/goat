import { useMemo, type ReactNode } from "react";
import { Pressable, ScrollView, Text, View, useWindowDimensions } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { goatBotTableTsv } from "./goatBotDocumentText";
import { useGoatBotCopyFeedback } from "./useGoatBotCopyFeedback";

/** The width a table column gets before the card scrolls sideways. */
const COLUMN_WIDTH = 148;
/** The chat's side padding; the card may use the rest of the row. */
const ROW_INSET = 32;
const SPOKEN = { target: "table", copied: "Table copied", failed: "Couldn't copy the table" };

/**
 * A table from a bot reply in its own card: wide tables scroll sideways inside the card instead of
 * squeezing their columns, and Copy table puts its cells on the clipboard tab-separated, so they
 * paste into a spreadsheet as cells, as on web.
 */
export function GoatBotTableCard(props: {
  /** The table drawn by the chat's Markdown renderer, so its links and selection keep working. */
  readonly children: ReactNode;
  readonly columns: number;
  /** The table as the bot wrote it, with any link definitions it uses, for copying. */
  readonly markdown: string;
}) {
  const label = useScaledTextRole("label");
  const available = useWindowDimensions().width - ROW_INSET;
  const width = Math.max(available - 28, props.columns * COLUMN_WIDTH);
  const tsv = useMemo(() => goatBotTableTsv(props.markdown), [props.markdown]);
  const { copied, copy } = useGoatBotCopyFeedback(SPOKEN);
  return (
    <View
      className="self-stretch border border-goat-bot-message-border bg-goat-bot-message"
      style={{ borderRadius: 18, paddingVertical: 9, overflow: "hidden" }}
    >
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={width > available}
        contentContainerStyle={{ paddingHorizontal: 14 }}
      >
        <View style={{ width }}>{props.children}</View>
      </ScrollView>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={copied ? "Copied" : "Copy table"}
        accessibilityHint="Copies the cells, ready to paste into a spreadsheet"
        onPress={() => void copy(tsv)}
        className="min-h-[44px] min-w-[44px] flex-row items-center gap-1.5 self-start"
        style={{ paddingHorizontal: 14 }}
      >
        <SymbolView
          name={copied ? "checkmark" : "doc.on.doc"}
          size={13}
          tintColorClassName="accent-icon-muted"
        />
        <Text className="text-foreground-muted" style={label}>
          {copied ? "Copied" : "Copy table"}
        </Text>
      </Pressable>
    </View>
  );
}
