import { requireOptionalNativeModule } from "expo";
import { Platform } from "react-native";

interface MemoryPressureEvent {
  /** Android `ComponentCallbacks2` trim level; 80 for `onLowMemory`. */
  readonly level: number;
}

interface GoatMemoryPressureModule {
  readonly addListener: (
    eventName: "onMemoryPressure",
    listener: (event: MemoryPressureEvent) => void,
  ) => { readonly remove: () => void };
}

/**
 * Android's memory warnings. React Native's AppState emits `memoryWarning` on iOS only; on Android
 * GoatMemoryPressure forwards `onTrimMemory` levels that mean real pressure (not UI_HIDDEN).
 */
export function subscribeAndroidMemoryPressure(
  listener: () => void,
): { readonly remove: () => void } | null {
  if (Platform.OS !== "android") return null;
  const module = requireOptionalNativeModule<GoatMemoryPressureModule>("GoatMemoryPressure");
  return module?.addListener("onMemoryPressure", () => listener()) ?? null;
}

