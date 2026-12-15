import { useState, type ReactNode } from "react";
import { View } from "react-native";
import { boardSplit } from "./boardPresentation";

export function MobileBoardAdaptiveSplit({
  overview,
  detail,
  compact,
}: {
  readonly overview: ReactNode;
  readonly detail: ReactNode;
  readonly compact: ReactNode;
}) {
  const [width, setWidth] = useState(0);
  return (
    <View className="flex-1" onLayout={(event) => setWidth(event.nativeEvent.layout.width)}>
      {boardSplit(width) ? (
        <View className="flex-1 flex-row">
          <View className="flex-1" style={{ minWidth: 320 }}>
            {overview}
          </View>
          <View className="flex-1" style={{ minWidth: 320 }}>
            {detail}
          </View>
        </View>
      ) : (
        <View className="flex-1">{compact}</View>
      )}
    </View>
  );
}
