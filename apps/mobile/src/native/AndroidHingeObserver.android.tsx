import { requireNativeView, requireOptionalNativeModule } from "expo";
import type { NativeSyntheticEvent, ViewProps } from "react-native";
import type { VerticalHinge } from "../lib/layout";
import type { AndroidHingeChange } from "./AndroidHingeObserver";

interface HingeEvent extends Partial<VerticalHinge> {
  readonly windowX?: number;
  /** Newer builds: the whole display feature in window dp (bounds, axis, state, separation, occlusion). */
  readonly feature?: unknown;
}

interface ObserverProps extends ViewProps {
  readonly onHingeChange: (event: NativeSyntheticEvent<HingeEvent>) => void;
}

// A binary without the fold observer (or a test runtime without Expo views) renders nothing.
function resolveObserver() {
  try {
    if (!requireOptionalNativeModule("GoatFoldPosture")) return null;
    return requireNativeView<ObserverProps>("GoatFoldPosture");
  } catch (error) {
    if (__DEV__) console.warn("GoatFoldPosture is unavailable; fold-aware layout is off.", error);
    return null;
  }
}
const Observer = resolveObserver();

/**
 * Reports the window's fold. `hinge` and `windowHinge` are the book-posture vertical hinge older
 * consumers read (view and window coordinates); `feature` is the full display feature when the native
 * build sends one (FULL occlusion, horizontal folds), or null.
 */
export function AndroidHingeObserver(props: { readonly onChange: AndroidHingeChange }) {
  if (!Observer) return null;
  return (
    <Observer
      pointerEvents="none"
      onHingeChange={({ nativeEvent }) => {
        const { x, width, windowX } = nativeEvent;
        const feature = nativeEvent.feature ?? null;
        if (x === undefined || width === undefined || windowX === undefined) {
          props.onChange(null, null, feature);
          return;
        }
        props.onChange({ x, width }, { x: windowX, width }, feature);
      }}
      style={{ position: "absolute", top: 0, bottom: 0, left: 0, right: 0 }}
    />
  );
}
