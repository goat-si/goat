import { useState } from "react";
import type { ViewStyle } from "react-native";
import * as Reanimated from "react-native-reanimated";
import type { SharedValue, WithTimingConfig } from "react-native-reanimated";
import { MOTION_EASE_OUT_BEZIER } from "./motionTokens";

/** Reads an export without throwing when a test uses a partial `vi.mock("react-native-reanimated")`. */
export function readReanimatedExport<K extends keyof typeof Reanimated>(
  key: K,
): (typeof Reanimated)[K] | undefined {
  try {
    return Reanimated[key];
  } catch {
    return undefined;
  }
}

function createFallbackBox<T>(initial: T): SharedValue<T> {
  let current = initial;
  return {
    get value() {
      return current;
    },
    set value(next: T) {
      current = next;
    },
    get() {
      return current;
    },
    set(next: T) {
      current = next;
    },
  } as unknown as SharedValue<T>;
}

function useFallbackSharedValue<T>(initial: T): SharedValue<T> {
  const [box] = useState(() => createFallbackBox(initial));
  return box;
}

function useFallbackAnimatedStyle<T extends ViewStyle>(updater: () => T): T {
  return updater();
}

export const useSafeSharedValue =
  readReanimatedExport("useSharedValue") ?? useFallbackSharedValue;

export const useSafeAnimatedStyle: <T extends ViewStyle>(updater: () => T) => T =
  (readReanimatedExport("useAnimatedStyle") as
    | (<T extends ViewStyle>(updater: () => T) => T)
    | undefined) ?? useFallbackAnimatedStyle;

export function resolveEaseOutTimingConfig(duration: number): WithTimingConfig {
  const easing = readReanimatedExport("Easing");
  const reduceMotion = readReanimatedExport("ReduceMotion");
  const easeOut =
    typeof easing?.bezier === "function"
      ? easing.bezier(
          MOTION_EASE_OUT_BEZIER[0],
          MOTION_EASE_OUT_BEZIER[1],
          MOTION_EASE_OUT_BEZIER[2],
          MOTION_EASE_OUT_BEZIER[3],
        )
      : undefined;
  return {
    duration,
    ...(easeOut ? { easing: easeOut } : {}),
    ...(reduceMotion?.System !== undefined ? { reduceMotion: reduceMotion.System } : {}),
  };
}

export function resolvePulseTimingConfig(duration: number): WithTimingConfig {
  const easing = readReanimatedExport("Easing");
  const reduceMotion = readReanimatedExport("ReduceMotion");
  const easeInOut =
    typeof easing?.inOut === "function" && easing.ease ? easing.inOut(easing.ease) : undefined;
  return {
    duration,
    ...(easeInOut ? { easing: easeInOut } : {}),
    ...(reduceMotion?.System !== undefined ? { reduceMotion: reduceMotion.System } : {}),
  };
}

export function safeCancelAnimation<T>(shared: SharedValue<T>): void {
  const cancel = readReanimatedExport("cancelAnimation");
  if (typeof cancel === "function") {
    cancel(shared);
  }
}

/** React-Compiler-safe SharedValue writer (uses Reanimated 4 `.set()` with plain-mock fallback). */
export function setSharedValue<T>(shared: SharedValue<T>, next: T): void {
  if (typeof (shared as { set?: (value: T) => void }).set === "function") {
    shared.set(next);
    return;
  }
  shared.value = next;
}
