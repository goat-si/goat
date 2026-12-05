import { useEffect } from "react";
import { AppState } from "react-native";
import { scheduleOnUI } from "react-native-worklets";

import { subscribeAndroidMemoryPressure } from "../native/AndroidMemoryPressure";
import { evictOnMemoryWarning } from "./memoryWarningEviction";

function collectUiRuntimeGarbage() {
  "worklet";
  const gc = (globalThis as { gc?: () => void }).gc;
  if (typeof gc === "function") gc();
}

/**
 * On an iOS memory warning or Android memory pressure: drop what the app can rebuild (thread
 * histories nobody shows, decoded images, video thumbnails), then collect the worklet runtime too,
 * since the OS warning collects only React Native's heap. Also collects the worklet runtime on
 * backgrounding (Android sends no `memoryWarning` event and idle worklets retain shadow nodes).
 */
export function useUiRuntimeMemoryWarningGc() {
  useEffect(() => {
    const onMemoryWarning = () => {
      evictOnMemoryWarning();
      const gc = (globalThis as { gc?: () => void }).gc;
      if (typeof gc === "function") gc();
      scheduleOnUI(collectUiRuntimeGarbage);
    };
    const onAppStateChange = (state: string) => {
      if (state === "background") {
        scheduleOnUI(collectUiRuntimeGarbage);
      }
    };
    const subscription = AppState.addEventListener("memoryWarning", onMemoryWarning);
    const appStateSubscription = AppState.addEventListener("change", onAppStateChange);
    const androidPressure = subscribeAndroidMemoryPressure(onMemoryWarning);
    return () => {
      subscription.remove();
      appStateSubscription.remove();
      androidPressure?.remove();
    };
  }, []);
}

