import { createContext, use, type ReactNode } from "react";
import * as ReactNative from "react-native";
import { View, type StyleProp, type ViewStyle } from "react-native";
import * as SafeArea from "react-native-safe-area-context";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { NativeHeaderHeightProvider, useNativeHeaderHeightContext } from "./headerHeightBridge";
import { NativeColumnLayoutMetricsContext } from "./native-column-layout-metrics-context";

export const NativeHeaderTopInsetConsumedContext = createContext(false);

export function useNativeHeaderTopInsetConsumed(): boolean {
  return use(NativeHeaderTopInsetConsumedContext);
}

export function resolveNativeHeaderTopInset(input: {
  readonly platformOs: string | undefined;
  readonly enabled: boolean;
  readonly alreadyConsumed: boolean;
  readonly columnSafeAreaTop: number | undefined;
  readonly headerHeight: number | undefined;
  readonly safeAreaTop: number;
}): number {
  if (input.platformOs !== "ios" || !input.enabled || input.alreadyConsumed) {
    return 0;
  }
  // Treat 0 as a valid measured inset whenever UIKit or an ancestor reports 0.
  return input.columnSafeAreaTop ?? input.headerHeight ?? input.safeAreaTop;
}

/**
 * Single top-inset owner for fixed-top, composite, banner, error, denied, or fallback screens
 * under an iOS V5 sibling native header (`createV5StackNavigator.ios.tsx`).
 *
 * Reads the settled column/provider top inset synchronously (avoiding Fabric `SafeAreaView`'s
 * zero-initialized state jump on branch swaps) and zeroes `top` in downstream safe-area,
 * header-height, and column-metrics contexts so no descendant can double-pad.
 * Always keeps a stable provider tree regardless of `enabled`, so toggling `enabled` never
 * unmounts/remounts children (preventing editor draft loss or WebView reload loops).
 * Adds zero top padding on Android, when `enabled={false}`, or when nested inside another owner.
 */
export function NativeHeaderTopInset(props: {
  readonly enabled?: boolean;
  /** Set `false` for fixed-height top rows (e.g. a mode switch or banner) instead of full-screen wrappers. */
  readonly flex?: boolean;
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly testID?: string;
  readonly children: ReactNode;
}) {
  const insets = useSafeAreaInsets();
  const headerHeight = useNativeHeaderHeightContext();
  const columnMetrics = use(NativeColumnLayoutMetricsContext);
  const alreadyConsumed = use(NativeHeaderTopInsetConsumedContext);
  const platformOs = "Platform" in ReactNative ? ReactNative.Platform?.OS : undefined;
  const enabled = props.enabled !== false;
  const active = platformOs === "ios" && enabled && !alreadyConsumed;
  const topInset = resolveNativeHeaderTopInset({
    platformOs,
    enabled,
    alreadyConsumed,
    columnSafeAreaTop: columnMetrics?.safeArea.top,
    headerHeight,
    safeAreaTop: insets?.top ?? 0,
  });

  const resolvedClassName =
    props.className ?? (props.flex === false ? undefined : "flex-1");
  const resolvedStyle =
    topInset > 0 ? [props.style, { paddingTop: topInset }] : props.style;

  // Keep the provider tree shape identical across `enabled` toggles so React updates context
  // values in place instead of unmounting/remounting the subtree.
  const nextConsumed = alreadyConsumed || active;
  const nextHeaderHeight = active ? 0 : headerHeight;
  const nextColumnMetrics =
    active && columnMetrics
      ? { ...columnMetrics, safeArea: { ...columnMetrics.safeArea, top: 0 } }
      : columnMetrics;
  const nextInsets =
    active
      ? {
          top: 0,
          right: insets?.right ?? 0,
          bottom: insets?.bottom ?? 0,
          left: insets?.left ?? 0,
        }
      : insets;

  const inner: ReactNode = (
    <NativeHeaderTopInsetConsumedContext value={nextConsumed}>
      <NativeHeaderHeightProvider value={nextHeaderHeight}>
        <NativeColumnLayoutMetricsContext value={nextColumnMetrics}>
          {props.children}
        </NativeColumnLayoutMetricsContext>
      </NativeHeaderHeightProvider>
    </NativeHeaderTopInsetConsumedContext>
  );

  const SafeAreaInsetsCtx =
    "SafeAreaInsetsContext" in SafeArea ? SafeArea.SafeAreaInsetsContext : undefined;

  return (
    <View testID={props.testID} className={resolvedClassName} style={resolvedStyle}>
      {SafeAreaInsetsCtx ? (
        <SafeAreaInsetsCtx value={nextInsets}>{inner}</SafeAreaInsetsCtx>
      ) : (
        inner
      )}
    </View>
  );
}
