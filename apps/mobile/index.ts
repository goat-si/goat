// Must stay first: the render counter wraps the DevTools hook before any React commit.
import "./src/features/development/render-counter-entry";
// Before App: records the reason of a fatal JavaScript error for Settings > Diagnostics.
import "./src/features/diagnostics/fatal-error-recorder-entry";
// Must precede App: downgrades expo-notifications's import-time Keychain -34018 error on unsigned iOS Simulator builds.
import "./src/persistence/simulator-notifications-entry";
import { registerRootComponent } from "expo";
import * as Device from "expo-device";
import "react-native-gesture-handler";
import { LogBox, Platform } from "react-native";
import { featureFlags } from "react-native-screens";

import App from "./src/App";
import { initAndroidWindowFocusTracking } from "./src/components/ui/useSecretReveal";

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

registerRootComponent(App);
