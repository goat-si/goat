import * as Device from "expo-device";
import { Platform } from "react-native";

import { installSimulatorNotificationsConsoleFilter } from "./simulator-keychain-fallback";

// Unsigned iOS Simulator builds lack Keychain entitlements (-34018); expo-notifications reads
// persisted server registration info at import time and logs console.error on startup.
// LogBox.ignoreLogs only affects dev overlays, so downgrade this exact error to console.warn
// before App imports expo-notifications so Release Hermes logs remain free of false errors.
if (Platform.OS === "ios" && Device.isDevice === false) {
  installSimulatorNotificationsConsoleFilter();
}
