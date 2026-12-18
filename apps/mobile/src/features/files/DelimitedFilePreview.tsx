/* oxlint-disable react/no-array-index-key -- Captured table cells have stable positions and may contain identical values. */
import { LegendList } from "@legendapp/list/react-native";
import { memo, useState } from "react";
import { Platform, ScrollView, useWindowDimensions, View } from "react-native";
import type { parseDelimitedPreview } from "@goat2/client/delimited-preview";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { FilePreviewNotice } from "./FilePreviewFeedback";

// Matches the cell's `w-48` class.
const CELL_WIDTH = 192;
// One line of text-sm plus the cell's vertical padding and bottom border.
const ESTIMATED_ROW_HEIGHT = 38;

const DelimitedRow = memo(function DelimitedRow(props: {
  readonly cells: ReadonlyArray<string>;
  readonly header: boolean;
}) {
  return (
    <View className={props.header ? "flex-row bg-subtle" : "flex-row"}>
      {props.cells.map((cell, columnIndex) => (
        <View key={columnIndex} className="w-48 border-r border-b border-border px-3 py-2">
          <Text
            selectable
            className={
              props.header ? "text-sm font-goat-semibold text-foreground" : "text-sm text-foreground"
            }
          >
            {cell}
          </Text>
        </View>
      ))}
    </View>
  );
});

export function DelimitedFilePreview(props: {
  readonly table: ReturnType<typeof parseDelimitedPreview>;
  readonly topInsetHandled?: boolean;
}) {
  const gt = useSafeGT();
  const { width: windowWidth } = useWindowDimensions();
  const [viewportWidth, setViewportWidth] = useState<number | null>(null);
  const visibleWidth = viewportWidth ?? windowWidth;
  let columnCount = 0;
  for (const row of props.table.rows) columnCount = Math.max(columnCount, row.length);
  // LegendList positions rows absolutely, so the rows cannot widen it inside the sideways scroll.
  const tableWidth = Math.max(columnCount * CELL_WIDTH, visibleWidth);

  return (
    <ScrollView
      horizontal
      className="flex-1"
      onLayout={(event) => setViewportWidth(event.nativeEvent.layout.width)}
    >
      <View style={{ width: tableWidth }}>
        <LegendList
          renderScrollComponent={Platform.OS === "ios" ? NativeScrollView : undefined}
          className="flex-1"
          contentInsetAdjustmentBehavior={props.topInsetHandled ? "never" : "automatic"}
          data={props.table.rows}
          keyExtractor={(_row, rowIndex) => String(rowIndex)}
          getItemType={(_row, rowIndex) => (rowIndex === 0 ? "header" : "row")}
          recycleItems
          estimatedItemSize={ESTIMATED_ROW_HEIGHT}
          ListHeaderComponent={
            props.table.truncated ? (
              // The notice stays as wide as the screen while the table scrolls sideways.
              <View style={{ width: visibleWidth }}>
                <FilePreviewNotice>
                  {gt("Table limited to the first 100 rows and 30 columns. Source shows the rest.")}
                </FilePreviewNotice>
              </View>
            ) : null
          }
          renderItem={({ item, index }) => <DelimitedRow cells={item} header={index === 0} />}
        />
      </View>
    </ScrollView>
  );
}
