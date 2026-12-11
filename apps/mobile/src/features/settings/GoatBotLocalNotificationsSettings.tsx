import { settlePromise } from "@goat2/client-runtime/state/runtime";
import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { useState } from "react";
import { Linking } from "react-native";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import { runtime } from "../../lib/runtime";
import { useNotificationPermissionStatus } from "../../lib/useNotificationPermissionStatus";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import {
  requestAgentNotificationPermission,
  sendTestNotification,
} from "../agent-awareness/notificationPermissions";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

export function GoatBotLocalNotificationsSettings() {
  const gt = useSafeGT();
  const [status, setStatus] = useNotificationPermissionStatus();
  const [requesting, setRequesting] = useState(false);
  const [testSent, setTestSent] = useState(false);
  const preferences = useAtomValue(mobilePreferencesAtom);
  const update = useAtomSet(updateMobilePreferencesAtom);
  const loaded = AsyncResult.isSuccess(preferences);
  const alertsOn = loaded && preferences.value.goatBotLocalAlerts !== false;
  const enabled = alertsOn && status === "enabled";
  const toggle = async (value: boolean) => {
    if (!value) {
      update({ goatBotLocalAlerts: false });
      return;
    }
    setRequesting(true);
    const result = await settlePromise(() =>
      runtime.runPromise(requestAgentNotificationPermission),
    );
    setRequesting(false);
    if (result._tag === "Failure") {
      Dialog.alert(gt("Notifications unavailable"), gt("Could not request notification permission."));
    } else if (result.value.type === "granted") {
      setStatus("enabled");
      update({ goatBotLocalAlerts: true });
    } else if (result.value.type === "denied") {
      setStatus("disabled");
      Dialog.alert(
        gt("Notifications disabled"),
        gt("Allow notifications for GOAT in system settings."),
        [
          { text: gt("Cancel"), style: "cancel" },
          { text: gt("Open settings"), onPress: () => void Linking.openSettings() },
        ],
      );
    }
  };
  const sendTest = async () => {
    setTestSent(false);
    const result = await settlePromise(() =>
      sendTestNotification({
        title: gt("GOAT test notification"),
        body: gt("Alerts from your computers will look like this."),
      }),
    );
    if (result._tag === "Failure") {
      Dialog.alert(gt("Notifications unavailable"), gt("Could not send a test notification."));
      return;
    }
    setTestSent(true);
  };

  return (
    <SettingsSection title={gt("GOAT Bot")}>
      <SettingsSwitchRow
        icon="bell.badge"
        label={gt("Bot alerts on this device")}
        subtitle={gt("Show alerts from paired computers while GOAT is running.")}
        value={enabled}
        disabled={!loaded || requesting || status === "checking" || status === "unsupported"}
        onValueChange={(value) => void toggle(value)}
      />
      {status === "undetermined" ? (
        <SettingsRow
          icon="bell.badge"
          label={gt("Allow notifications")}
          value={gt("GOAT has not asked for notification permission on this device yet.")}
          valuePosition="below"
          disabled={requesting}
          onPress={() => void toggle(true)}
        />
      ) : null}
      {status === "disabled" ? (
        <SettingsRow
          icon="gearshape"
          label={gt("Open system notification settings")}
          value={gt(
            "Notifications are off in system settings. Enable them there and return here to refresh automatically.",
          )}
          valuePosition="below"
          onPress={() => void Linking.openSettings()}
        />
      ) : null}
      {enabled ? (
        <SettingsRow
          icon="bolt"
          label={gt("Send test notification")}
          {...(testSent ? { value: gt("Test notification sent."), valuePosition: "below" as const } : {})}
          onPress={() => void sendTest()}
        />
      ) : null}
    </SettingsSection>
  );
}
