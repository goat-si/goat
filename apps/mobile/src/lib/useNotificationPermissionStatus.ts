import { reportAtomCommandResult, settlePromise } from "@goat2/client-runtime/state/runtime";
import * as Notifications from "expo-notifications";
import { useCallback, useEffect, useRef, useState } from "react";
import { AppState, Platform } from "react-native";

/**
 * "undetermined": the phone never asked, so the OS prompt is still one tap away (on iOS the app is not even listed in
 * system notification settings until it asks). "disabled": the person (or the OS) turned notifications off.
 */
export type NotificationStatus = "checking" | "enabled" | "undetermined" | "disabled" | "unsupported";

async function readNotificationStatus(): Promise<NotificationStatus> {
  if (Platform.OS !== "ios" && Platform.OS !== "android") return "unsupported";
  const result = await settlePromise(() => Notifications.getPermissionsAsync());
  if (result._tag === "Failure") {
    reportAtomCommandResult(result, { label: "notification permission refresh" });
    return "disabled";
  }
  if (result.value.granted) return "enabled";
  return result.value.status === "undetermined" && result.value.canAskAgain ? "undetermined" : "disabled";
}

export function useNotificationPermissionStatus() {
  const [status, setStatus] = useState<NotificationStatus>("checking");
  const revision = useRef(0);
  const setNotificationStatus = useCallback((next: NotificationStatus) => {
    revision.current += 1;
    setStatus(next);
  }, []);
  // oxlint-disable-next-line goat/react-effect-budget -- Observes native permissions on mount and foreground, releasing the native listener on unmount.
  useEffect(() => {
    let mounted = true;
    const refresh = async () => {
      const requested = ++revision.current;
      const next = await readNotificationStatus();
      if (mounted && requested === revision.current) setStatus(next);
    };
    void refresh();
    const subscription = AppState.addEventListener("change", (state) => {
      if (state === "active") void refresh();
    });
    return () => {
      mounted = false;
      subscription.remove();
    };
  }, []);
  return [status, setNotificationStatus] as const;
}
