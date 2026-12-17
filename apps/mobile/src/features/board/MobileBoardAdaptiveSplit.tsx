import { useState, type ReactNode } from "react";
import { ScrollView, View } from "react-native";
import { boardFooterMaxHeight, boardSplit } from "./boardPresentation";

/**
 * Wide: overview and detail side by side, the footer (steering, live work) below them. Phone (62% sheet): the
 * overview and the footer share one scroll and the detail gets an equal share; both panes grow from zero, since a
 * content-sized overview scroll would leave the timeline no height at all.
 * In a short window (tablet landscape with the keyboard up) the footer gives the panes most of the height.
 */
export function MobileBoardAdaptiveSplit({
  overview,
  detail,
  footer,
}: {
  readonly overview: ReactNode;
  readonly detail: ReactNode;
  readonly footer: ReactNode;
}) {
  const [size, setSize] = useState({ width: 0, height: 0 });
  return (
    <View
      className="flex-1"
      onLayout={(event) => setSize({ width: event.nativeEvent.layout.width, height: event.nativeEvent.layout.height })}
    >
      {boardSplit(size.width) ? (
        <>
          <View className="flex-1 flex-row">
            <View className="flex-1" style={{ minWidth: 320 }}>
              <ScrollView keyboardShouldPersistTaps="handled">{overview}</ScrollView>
            </View>
            <View className="flex-1" style={{ minWidth: 320 }}>
              {detail}
            </View>
          </View>
          <ScrollView keyboardShouldPersistTaps="handled" style={{ maxHeight: boardFooterMaxHeight(size.height) }}>
            {footer}
          </ScrollView>
        </>
      ) : (
        <>
          <ScrollView className="flex-1" keyboardShouldPersistTaps="handled">
            {overview}
            {footer}
          </ScrollView>
          <View className="flex-1">{detail}</View>
        </>
      )}
    </View>
  );
}
