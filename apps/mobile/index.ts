// Must stay first: the render counter wraps the DevTools hook before any React commit.
import "./src/features/development/render-counter-entry";
// Before App: records the reason of a fatal JavaScript error for Settings > Diagnostics.
import "./src/features/diagnostics/fatal-error-recorder-entry";
// Must precede App: downgrades expo-notifications's import-time Keychain -34018 error on unsigned iOS Simulator builds.
import "./src/persistence/simulator-notifications-entry";
import { registerRootComponent } from "expo";
import * as Device from "expo-device";
import * as SplashScreen from "expo-splash-screen";
import type { ComponentType } from "react";
import "react-native-gesture-handler";
import { LogBox, Platform } from "react-native";
import { featureFlags } from "react-native-screens";

import { initAndroidWindowFocusTracking } from "./src/components/ui/useSecretReveal";
import { createDeferredAppRoot } from "./src/deferredAppRoot";

// Hold the native splash eagerly before Frame-0 registers, while heavy App modules defer past first frame.
void SplashScreen.preventAutoHideAsync().catch(() => {});

// Enables iOS FormSheet sizing for nested native stacks in non-fitToContents sheets.
featureFlags.experiment.synchronousScreenUpdatesEnabled = true;

if (Platform.OS === "android") {
  initAndroidWindowFocusTracking();
}

if (process.env.EXPO_PUBLIC_SHOWCASE === "1") {
  LogBox.ignoreAllLogs();
} else if (Platform.OS === "ios" && Device.isDevice === false) {
  // Unsigned iOS Simulator builds lack Keychain entitlements (-34018); expo-notifications reads
  // persisted server registration info at import time and logs console.error on startup.
  LogBox.ignoreLogs([
    /\[expo-notifications\] Error reading persisted server registration info:[\s\S]*(?:A required entitlement (?:is not|isn['’]t) present|-34018|ERR_NOTIFICATIONS_KEYCHAIN_ACCESS)/i,
  ]);
}

// Defer evaluating the full App module graph past Frame-0 root registration; literal require("./src/App")
// keeps Metro bundling and the static Hermes runtime safety walker wired to the full graph.
const DeferredRoot = createDeferredAppRoot({
  loadApp: () => (require("./src/App") as { readonly default: ComponentType }).default,
});

registerRootComponent(DeferredRoot);
