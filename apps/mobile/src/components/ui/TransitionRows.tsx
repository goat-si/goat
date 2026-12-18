import { startTransition, useEffect, useState, type ReactNode } from "react";
import { View } from "react-native";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";

/** Static even while prewarmed. No shimmer loop, data reads or focus targets. */
export function TransitionRows(props?: { readonly insetTop?: boolean }) {
  const rows = (
    <View
      testID="transition-rows"
      className="flex-1 gap-5 p-4"
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
    >
      {[0, 1, 2].map((row) => (
        <View key={row} className="flex-row items-center gap-3">
          <View className="size-9 rounded-full bg-subtle-strong" />
          <View className="flex-1 gap-2">
            <View className="h-3 w-1/2 rounded-full bg-subtle-strong" />
            <View className="h-3 w-3/4 rounded-full bg-subtle" />
          </View>
        </View>
      ))}
    </View>
  );
  return props?.insetTop ? <NativeHeaderTopInset>{rows}</NativeHeaderTopInset> : rows;
}

/** Give Fabric a mount opportunity before evaluating the body. A hidden Activity
 * disconnects this effect but retains an already hydrated child and its scroll owner. */
export function AfterFirstPaint(props: {
  readonly children: ReactNode;
  readonly fallback?: ReactNode;
  readonly insetFallbackTop?: boolean;
}) {
  const [ready, setReady] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- cancel pending frame work on pop or Activity hide
  useEffect(() => {
    if (ready) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => startTransition(() => setReady(true)));
    });
    return () => cancelAnimationFrame(frame);
  }, [ready]);
  return ready ? props.children : (props.fallback ?? <TransitionRows insetTop={props.insetFallbackTop} />);
}
