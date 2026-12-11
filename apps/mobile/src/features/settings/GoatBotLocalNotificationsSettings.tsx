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
import { requestAgentNotificationPermission } from "../agent-awareness/notificationPermissions";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

export function GoatBotLocalNotificationsSettings() {
  const gt = useSafeGT();
  const [status, setStatus] = useNotificationPermissionStatus();
  const [requesting, setRequesting] = useState(false);
  const preferences = useAtomValue(mobilePreferencesAtom);
  const update = useAtomSet(updateMobilePreferencesAtom);
  const loaded = AsyncResult.isSuccess(preferences);
  const enabled = loaded && preferences.value.goatBotLocalAlerts !== false && status === "enabled";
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
    </SettingsSection>
  );
}
