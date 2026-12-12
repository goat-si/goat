// The react-native values composerImages loads lazily, so modules that import it never load react-native in Node
// tests. Never import("react-native") itself: Metro reads every react-native export for it, and the deprecated
// PushNotificationIOS getter throws a fatal error in Release (hermesRuntimeSafety.test.ts). Re-exporting
// named values here keeps that read to these two.
export { AppState, Platform } from "react-native";
