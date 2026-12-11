import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { memo, type Ref } from "react";
import { StyleSheet, View } from "react-native";
import type { MobileBotHomeItem } from "./MobileBotTaskList";

// Section labels and one-line card rows, Home's most common entries, are about this tall; the
// list measures every entry it mounts and places the rest by their average.
const ESTIMATED_ENTRY_HEIGHT = 48;
// The status card scrolls away above the tab row, which sticks to the top.
const STICKY_TABS = [1];

/** One Home entry; a carded entry draws its share of the grouped card's border. */
const MobileBotHomeEntry = memo(function MobileBotHomeEntry(props: {
  readonly item: MobileBotHomeItem;
}) {
  const { card } = props.item;
  if (!card) return <>{props.item.render()}</>;
  const top = card === "first" || card === "only";
  const bottom = card === "last" || card === "only";
  return (
    <View
      className={`min-h-[44px] justify-center border-border bg-grouped-card px-3 ${top ? "rounded-t-2xl" : ""} ${bottom ? "rounded-b-2xl" : ""}`}
      style={{
        borderLeftWidth: StyleSheet.hairlineWidth,
        borderRightWidth: StyleSheet.hairlineWidth,
        borderTopWidth: StyleSheet.hairlineWidth,
        borderBottomWidth: bottom ? StyleSheet.hairlineWidth : 0,
      }}
    >
      {props.item.render()}
    </View>
  );
});

const entryKey = (item: MobileBotHomeItem) => item.key;
const renderEntry = ({ item }: { readonly item: MobileBotHomeItem }) => (
  <MobileBotHomeEntry item={item} />
);

/**
 * Home's list. It mounts only the entries near the screen and reuses their containers while
 * scrolling. Each entry builds itself from the latest render, so a rebuilt entry re-renders its row;
 * state that must outlive a row (check-in drafts, note wordings, expanded work) lives in the sheet.
 */
export function MobileBotHomeList({
  ref,
  items,
  bottomInset,
  covered,
  onScrollBeginDrag,
}: {
  readonly ref: Ref<LegendListRef>;
  readonly items: ReadonlyArray<MobileBotHomeItem>;
  readonly bottomInset: number;
  /** A peek covers the list without unmounting it, so Back returns to the same place. */
  readonly covered: boolean;
  readonly onScrollBeginDrag: () => void;
}) {
  return (
    <LegendList
      ref={ref}
      testID="goat-bot-home-scroll"
      data={items}
      keyExtractor={entryKey}
      renderItem={renderEntry}
      recycleItems
      estimatedItemSize={ESTIMATED_ENTRY_HEIGHT}
      stickyHeaderIndices={STICKY_TABS}
      contentContainerStyle={{ paddingBottom: bottomInset }}
      // The keyboard insets the list, so a note's wording field and its buttons can scroll above
      // it, and a tap on a button lands while the keyboard is up.
      automaticallyAdjustKeyboardInsets
      keyboardShouldPersistTaps="handled"
      onScrollBeginDrag={onScrollBeginDrag}
      pointerEvents={covered ? "none" : "auto"}
      accessibilityElementsHidden={covered}
      importantForAccessibility={covered ? "no-hide-descendants" : "auto"}
    />
  );
}
