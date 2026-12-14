import Constants from "expo-constants";
import { Platform } from "react-native";

/**
 * True only on Android builds explicitly compiled with GOAT_ANDROID_SELF_UPDATE=1.
 * Always false on iOS and on Google Play AAB builds where the native module is excluded.
 */
export function isAndroidSelfUpdateBuildEnabled(): boolean {
  if (Platform?.OS !== "android") return false;
  const extra = Constants.expoConfig?.extra as Record<string, unknown> | undefined;
  return extra?.androidSelfUpdateEnabled === true;
}
