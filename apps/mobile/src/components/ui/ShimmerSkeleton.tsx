import { useEffect, useState } from "react";
import {
  AccessibilityInfo,
  Animated,
  Easing,
  View,
  type StyleProp,
  type ViewStyle,
} from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { AppText as Text } from "./AppText";

export const SYNC_STRIP_SHOW_DELAY_MS = 800;
const STATIC_SHIMMER_OPACITY = 0.65;

function useReduceMotion(): boolean {
  const [reduceMotion, setReduceMotion] = useState(false);

  // oxlint-disable-next-line goat/react-effect-budget -- syncs AccessibilityInfo reduce-motion preference
  useEffect(() => {
    let active = true;
    if (typeof AccessibilityInfo?.isReduceMotionEnabled === "function") {
      void AccessibilityInfo.isReduceMotionEnabled()
        .then((enabled) => {
          if (active) setReduceMotion(Boolean(enabled));
        })
        .catch(() => {});
    }
    const subscription =
      typeof AccessibilityInfo?.addEventListener === "function"
        ? AccessibilityInfo.addEventListener("reduceMotionChanged", (enabled) => {
            if (active) setReduceMotion(Boolean(enabled));
          })
        : null;
    return () => {
      active = false;
      subscription?.remove();
    };
  }, []);

  return reduceMotion;
}

function usePulseOpacity(active = true): Animated.Value {
  const [opacity] = useState(() => new Animated.Value(active ? 0.55 : STATIC_SHIMMER_OPACITY));

  useEffect(() => {
    if (!active) {
      opacity.setValue(STATIC_SHIMMER_OPACITY);
      return;
    }
    const loop = Animated.loop(
      Animated.sequence([
        Animated.timing(opacity, {
          toValue: 0.95,
          duration: 650,
          easing: Easing.inOut(Easing.ease),
          useNativeDriver: false,
        }),
        Animated.timing(opacity, {
          toValue: 0.45,
          duration: 650,
          easing: Easing.inOut(Easing.ease),
          useNativeDriver: false,
        }),
      ]),
    );
    loop.start();
    return () => {
      loop.stop();
    };
  }, [active, opacity]);

  return opacity;
}

export function ShimmerBlock(props: {
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly animated?: boolean;
}) {
  const reduceMotion = useReduceMotion();
  const shouldAnimate = (props.animated ?? true) && !reduceMotion;
  const opacity = usePulseOpacity(shouldAnimate);

  if (!shouldAnimate) {
    return (
      <View
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        className={cn("rounded-md bg-grouped-card", props.className)}
        style={[{ opacity: STATIC_SHIMMER_OPACITY }, props.style]}
      />
    );
  }

  return (
    <Animated.View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      className={cn("rounded-md bg-grouped-card", props.className)}
      style={[{ opacity }, props.style]}
    />
  );
}

/**
 * Layout-matched skeleton rows for uncached thread lists (~72px row rhythm).
 */
export function ThreadListSkeleton(props: {
  readonly rows?: number;
  readonly className?: string;
  readonly label?: string;
}) {
  const gt = useSafeGT();
  const count = props.rows ?? 5;
  return (
    <View
      accessibilityLabel={props.label ?? gt("Loading threads…")}
      accessibilityRole="progressbar"
      className={cn("w-full gap-2 px-4 py-3", props.className)}
    >
      {Array.from({ length: count }, (_, index) => (
        <View
          key={index}
          className="h-[72px] flex-row items-center gap-3 rounded-card border border-border bg-card px-3.5 py-3"
        >
          <ShimmerBlock className="h-9 w-9 rounded-full" />
          <View className="flex-1 gap-2">
            <View className="flex-row items-center justify-between gap-3">
              <ShimmerBlock
                className="h-3.5 rounded-md"
                style={{ width: index % 2 === 0 ? "62%" : "48%" }}
              />
              <ShimmerBlock className="h-3 w-10 rounded-md" />
            </View>
            <ShimmerBlock
              className="h-3 rounded-md"
              style={{ width: index % 3 === 0 ? "84%" : "70%" }}
            />
          </View>
        </View>
      ))}
    </View>
  );
}

/**
 * Three layout-matched message skeletons for tail-first progressive thread hydration.
 */
export function ThreadDetailSkeleton(props: {
  readonly count?: number;
  readonly className?: string;
}) {
  const gt = useSafeGT();
  const count = Math.max(1, props.count ?? 3);
  return (
    <View
      accessibilityLabel={gt("Loading conversation…")}
      accessibilityRole="progressbar"
      className={cn("w-full flex-1 gap-4 px-4 py-4", props.className)}
    >
      {Array.from({ length: count }, (_, index) => {
        const isUserBubble = index % 2 === 0;
        if (isUserBubble) {
          return (
            <View key={index} className="items-end">
              <View className="w-[74%] gap-2 rounded-card bg-user-bubble px-4 py-3">
                <ShimmerBlock className="h-3.5 w-[88%] rounded-md bg-grouped-card" />
                <ShimmerBlock className="h-3.5 w-[56%] rounded-md bg-grouped-card" />
              </View>
            </View>
          );
        }
        return (
          <View
            key={index}
            className="w-[88%] gap-2.5 rounded-card border border-border bg-card px-4 py-3.5"
          >
            <ShimmerBlock className="h-3.5 w-[92%] rounded-md" />
            <ShimmerBlock className="h-3.5 w-[78%] rounded-md" />
            <ShimmerBlock className="h-3.5 w-[44%] rounded-md" />
          </View>
        );
      })}
    </View>
  );
}

/**
 * Subtle non-blocking freshness strip shown above cached content only after > 800ms.
 */
export function NonBlockingSyncStrip(props: {
  readonly visible: boolean;
  readonly label?: string;
  readonly delayMs?: number;
  readonly className?: string;
}) {
  const gt = useSafeGT();
  const delayMs = props.delayMs ?? SYNC_STRIP_SHOW_DELAY_MS;
  const [shown, setShown] = useState(false);

  // oxlint-disable-next-line goat/react-effect-budget -- delays subtle syncing strip > 800ms so fast refreshes never flicker
  useEffect(() => {
    if (!props.visible) {
      setShown(false);
      return;
    }
    const timer = setTimeout(() => setShown(true), delayMs);
    return () => {
      clearTimeout(timer);
    };
  }, [props.visible, delayMs]);

  if (!props.visible || !shown) return null;

  return (
    <View
      accessibilityLiveRegion="polite"
      className={cn(
        "mx-4 mb-2 flex-row items-center gap-2 rounded-full border border-border bg-subtle px-3 py-1.5 self-start",
        props.className,
      )}
    >
      <ShimmerBlock className="h-2 w-2 rounded-full bg-foreground-muted" />
      <Text className="font-goat-medium text-2xs text-foreground-muted">
        {props.label ?? gt("Syncing…")}
      </Text>
    </View>
  );
}
