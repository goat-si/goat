import { isGoatConnectPushEnabled } from "@goat2/client/goat-connect";
import Constants from "expo-constants";
import { Platform } from "react-native";
import { supportsAndroidAgentNotifications } from "./androidNotifications";

function isIosNonPersonalTeamBuild(): boolean {
  return Platform.OS === "ios" && Constants.expoConfig?.extra?.iosPersonalTeamBuild !== true;
}

export function supportsAgentAwarenessPush() {
  return (
    isGoatConnectPushEnabled() &&
    (Platform.OS === "android"
      ? supportsAndroidAgentNotifications()
      : isIosNonPersonalTeamBuild())
  );
}

/**
 * Local/Pen-driven iOS Live Activities do not require GOAT Connect cloud push; they only need
 * a signed non-personal iOS build with the widgets extension target.
 */
export function supportsLocalLiveActivity(): boolean {
  return isIosNonPersonalTeamBuild();
}

/**
 * Apple Watch companion sync via WatchConnectivity requires a signed non-personal iOS build.
 */
export function supportsAppleWatchCompanion(): boolean {
  return isIosNonPersonalTeamBuild();
}
