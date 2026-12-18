import { useEffect } from "react";
import { AppState } from "react-native";
import { scheduleOnUI } from "react-native-worklets";

import { subscribeAndroidMemoryPressure } from "../native/AndroidMemoryPressure";
import { evictOnMemoryWarning, scheduleMobileCacheMaintenance } from "./memoryWarningEviction";

function collectUiRuntimeGarbage() {
  "worklet";
  const gc = (globalThis as { gc?: () => void }).gc;
  if (typeof gc === "function") gc();
}

function collectJsGarbage() {
  const gc = (globalThis as { gc?: () => void }).gc;
  if (typeof gc === "function") gc();
}

/**
 * On an iOS memory warning or Android memory pressure: drop what the app can rebuild (thread
 * histories nobody shows, decoded images, video thumbnails, trim hooks), then collect the worklet
 * runtime too, since the OS warning collects only React Native's heap. Backgrounding does the same
 * at once: iOS ended a backgrounded app within seconds on an iPhone 15 Pro Max (15 kills in 2
 * days), before any delayed trim could run, and Android sends no `memoryWarning` event. Also caps
 * the image caches and schedules the launch-time disk sweep.
 */
export function useUiRuntimeMemoryWarningGc() {
  useEffect(() => {
    const cancelMaintenance = scheduleMobileCacheMaintenance();
    const onMemoryWarning = () => {
      evictOnMemoryWarning("memory-warning");
      collectJsGarbage();
      scheduleOnUI(collectUiRuntimeGarbage);
    };
    const onAppStateChange = (state: string) => {
      if (state !== "background") return;
      evictOnMemoryWarning("background");
      collectJsGarbage();
      scheduleOnUI(collectUiRuntimeGarbage);
    };
    const subscription = AppState.addEventListener("memoryWarning", onMemoryWarning);
    const appStateSubscription = AppState.addEventListener("change", onAppStateChange);
    const androidPressure = subscribeAndroidMemoryPressure(onMemoryWarning);
    return () => {
      cancelMaintenance();
      subscription.remove();
      appStateSubscription.remove();
      androidPressure?.remove();
    };
  }, []);
}
